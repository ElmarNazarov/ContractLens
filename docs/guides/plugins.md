# Write a schema-import plugin

A plugin teaches ContractLens to read a schema format it does not know. It is a WebAssembly module
that takes the text of a schema and returns ContractLens types. It cannot do anything else: it has no
file, network or clock access, and it never touches the verifier.

The reference plugin in [`plugins/avro`](../../plugins/avro) reads Apache Avro record schemas. This
page uses it as the example. For plugins that add an
operation to mappings, see [runtime-adapter plugins](plugin-adapters.md).

## Use a plugin

A plugin is a directory with two files: `plugin.json` and the module it names. Build the reference
plugin inside the toolchain image (see the [install guide](install.md)):

```sh
cargo build --locked -p contractlens-plugin-avro --profile wasm --target wasm32-unknown-unknown
mkdir -p my-project/plugins/avro
cp plugins/avro/plugin.json my-project/plugins/avro/
cp "${CARGO_TARGET_DIR:-target}"/wasm32-unknown-unknown/wasm/contractlens_plugin_avro.wasm my-project/plugins/avro/
sha256sum my-project/plugins/avro/contractlens_plugin_avro.wasm
```

Declare it in `contractlens.yaml` with the digest you just computed, and name it as the format of a
schema:

```yaml
apiVersion: contractlens.io/v1
kind: Project
name: my-project
plugins:
  avro: {dir: plugins/avro, digest: "<sha256 of the module>"}
schemas:
  orders: {file: schemas/order.avsc, format: "plugin:avro"}
```

`contractlens schema inspect --file schemas/order.avsc --format plugin:avro` then shows the imported
types. Read them before you rely on a proof: every plugin import carries a `PLUGIN_IMPORT` warning as
a reminder.

## Pinning

The digest in the project file is what authorizes a module. Both `<hex>` and `sha256:<hex>` work.

| Situation | Result |
|---|---|
| the module's digest differs from the pin | `POLICY_DENIED`, exit 2 |
| the pin is empty | `POLICY_DENIED`; the message shows the digest to review and add |
| the format names a plugin the project does not declare | `POLICY_DENIED` |

The pin covers the module, not `plugin.json`. The digest of `plugin.json` is recorded next to the
module digest in the `PLUGIN_IMPORT` warning. The plugin version and module digest are also part of
the imported schema, so results stay traceable to the exact plugin. ContractLens never downloads a
plugin.

To update a plugin, replace the module, review what changed, and change the pin in the same commit.

## The manifest

```json
{
  "apiVersion": "contractlens.io/v1",
  "kind": "Plugin",
  "name": "avro",
  "version": "0.1.0",
  "license": "Apache-2.0",
  "capabilities": ["schema-import"],
  "formats": ["avro"],
  "wasm": "contractlens_plugin_avro.wasm"
}
```

`capabilities` must contain `schema-import`. `wasm` is a plain file name next to `plugin.json`; a path
is refused. `license` (an SPDX identifier) and `formats` are informational.

## The module

The module must import nothing. It exports its linear memory and three functions:

| Export | Signature | Purpose |
|---|---|---|
| `memory` | memory | the linear memory the host reads and writes |
| `cl_alloc` | `(len: i32) -> i32` | returns a pointer to `len` writable bytes |
| `cl_import` | `(ptr: i32, len: i32) -> i64` | imports one schema |
| `cl_free` | `(ptr: i32, len: i32)` | releases a buffer; today's host discards the instance instead of calling it |

The host writes this JSON into the buffer from `cl_alloc` and calls `cl_import`:

```json
{"name": "order", "text": "<the whole schema file>"}
```

`cl_import` returns `ptr << 32 | len` of a UTF-8 JSON result. On success:

```json
{"ok": {
  "root": "Order",
  "entities": {
    "Order": {"kind": "record", "closed": true, "fields": [
      {"name": "id", "required": true, "type": {"kind": "identifier", "namespace": "uuid", "maxLen": 36}},
      {"name": "cents", "required": true, "type": {"kind": "int", "min": 0}, "annotations": {"unit": "EUR-cent"}},
      {"name": "tags", "type": {"kind": "opaque", "reason": "maps are not supported"}}
    ]}
  }
}}
```

On failure: `{"error": {"message": "top-level schema must be a record"}}`.

Types are listed in the [DSL reference](../dsl-reference.md#types). In addition,
`{"kind": "ref", "name": "Address"}` points to another entity of the same result. `required` and
`nullable` are false unless you set them.

In Rust, the glue is about thirty lines. Copy `cl_alloc`, `cl_free`, `cl_import` and `out` from
[`plugins/avro/src/lib.rs`](../../plugins/avro/src/lib.rs) and write your own `run`. Build the crate as
a `cdylib` for `wasm32-unknown-unknown`. Any language works if the module has no imports.

### Rules for a good importer

- **Never drop what you do not understand.** Return `opaque` with a reason. Reading an opaque field is
  a type error, and obligations that depend on it are UNKNOWN. A dropped field or limit could lead to a
  proof about the wrong data.
- **Describe the data, not the name of the type.** Avro timestamps are integers on the wire, so the
  reference plugin returns `int` with the unit `epoch-ms`, not `timestamp`.
- **Do not narrow the schema.** A type that accepts less than the format does makes the proof cover
  less than real inputs.
- **Keep entity names free of dots.** Mapping references and annotation keys split on them.
- **Be deterministic.** The same text must give the same result.

## What the host checks

The host treats the result as untrusted. It computes the source digest itself and checks every type:

| Check | Failure |
|---|---|
| the result is JSON with `ok` or `error`; no unknown type or type key; `root` is one of the entities | `PLUGIN_FAILED` |
| every `ref` names a returned entity | `PLUGIN_BAD_REF` |
| integer and decimal ranges are not empty; decimal precision is 1 to 18 and scale is at most the precision | `PLUGIN_BAD_TYPE` |
| enums are non-empty and have unique values | `PLUGIN_BAD_TYPE` |
| length bounds are in order; a string `format` is `date-time` or `date` | `PLUGIN_BAD_TYPE` |
| patterns are at most 1024 bytes and supported | `PLUGIN_BAD_TYPE` |
| field names are non-empty and unique within a record | `PLUGIN_BAD_TYPE` |

Entity references then get the same cycle, depth and size checks as the built-in importers. Diagnostics
that a plugin returns are ignored.

The host cannot tell whether a well-formed type is the right one. A pinned plugin that maps `amount` to
the wrong scale produces valid proofs about the wrong schema. That is why importing warns you to review.

## Limits

Each import runs in a fresh sandbox with these limits:

| Limit | Value | When exceeded |
|---|---|---|
| Instructions (fuel) | 2 000 000 000 | `PLUGIN_FAILED` |
| Wall clock | 10 s | `PLUGIN_FAILED` |
| Memory, and size of the input | 64 MiB | `PLUGIN_FAILED` |
| Any import, such as WASI | not allowed | `PLUGIN_FAILED` |

[ADR-0003](../adr/0003-wasm-backend.md) describes the sandbox. The
[threat model](../threat-model.md) covers a malicious plugin.

## Test a plugin

Test the conversion as ordinary Rust first: the Avro crate also builds as an `rlib`, so unit tests call
`run` directly with a schema and compare the JSON. Cover each supported construct, one unsupported
construct that must come back `opaque`, and malformed input that must return an error.

Then test the built module through the host:

```sh
cargo test --locked -p contractlens-plugin-avro
cargo build --locked -p contractlens-plugin-avro --profile wasm --target wasm32-unknown-unknown
cargo test --locked -p contractlens-compile --test plugin_avro -- --nocapture
cargo test --locked -p contractlens-cli --test plugin -- --nocapture
```

Build the module before the last two commands. Without it they print `skipping: build plugins/avro for
wasm32 first` and still pass, unless `CONTRACTLENS_REQUIRE_PLUGIN=1` is set, as in CI. `contractlens plugin
test <dir>` runs the [contract suite](plugin-adapters.md#contract-suite) on the plugin directory.

[`crates/cli/tests/plugin.rs`](../../crates/cli/tests/plugin.rs) is a good template. It checks a normal
import, an unsupported construct, a wrong pin, an undeclared plugin and an error from the plugin.
