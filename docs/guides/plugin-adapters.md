# Runtime-adapter plugins

A runtime-adapter plugin adds typed, pure operations that a mapping can call: a check digit, a
code-list lookup, a legacy number format. It is an import-free WebAssembly module with a manifest.
For plugins that import a schema format, see [plugins.md](plugins.md).

## What a plugin cannot do

- **Prove anything.** There is no proof rule for a plugin operation. Every obligation that depends on
  one is UNKNOWN, with the operation named in the reason, so the verdict is never `verified`: a strict
  gate, `compile` and bundle export stay closed. Randomized tests still run the operation and are
  reported separately as `TESTED_PASS` or `TESTED_FAIL`. A test in which the plugin was denied,
  cancelled or stopped by a limit is not reported as evidence.
- **Reach the host.** There are no files, network, clock, randomness or environment. A module that
  imports a function is refused, as is a manifest that asks for a capability other than
  `runtime-adapter`.
- **Become part of an artifact.** Generated WASM, Python and TypeScript packages are self-contained and
  import-free. `compile` refuses a mapping that calls a plugin (`UNSUPPORTED`), also with
  `--allow-unverified`. Such a mapping runs on the reference interpreter: in `verify`, in
  `test --interpreter-only`, and in Rust programs that embed the engine
  (`contractlens_engine::adapters::serve`).

## Use a plugin

1. Read the plugin, then get its digest. `inspect` does not run the module.

   ```
   contractlens plugin inspect plugins/gtin
   ```

2. Declare it in `contractlens.yaml`. Without `capabilities` only `schema-import` is granted, so a
   runtime adapter needs an explicit grant. `version` is optional and pins the version too.

   ```yaml
   plugins:
     gtin:
       dir: plugins/gtin
       digest: sha256:<module digest>
       version: 0.1.0
       capabilities: [runtime-adapter]
   ```

3. Call it. `digest` is required: the mapping, and so every result, is bound to this build. `returns`
   must be the output type the plugin declares.

   ```yaml
   mapping:
     gtin:
       op: plugin
       plugin: gtin
       operation: normalize
       digest: sha256:<module digest>
       value: {op: field, path: code}
       returns: {kind: string, minLen: 14, maxLen: 14}
   ```

A missing or null operand stays missing or null and does not reach the plugin. To update a plugin,
change the digest in both places; earlier results become stale.

On the server the operator declares plugins in the server configuration under `plugins`, with the same
fields. A relative `dir` is relative to the working directory of the server. There is no endpoint to
upload or enable one, and the server does not start when a plugin does not match its pin. The installed
plugins are listed by `GET /v1/capabilities`. A schema imported with `format: plugin:<name>` passes the
same limits and checks as a built-in format, and the plugin's version and digests are recorded in the
schema revision and the audit event.

## Write a plugin

`plugins/gtin` is a complete example in Rust. Build it like this:

```
cargo build -p contractlens-plugin-gtin --profile wasm --target wasm32-unknown-unknown
```

### Manifest

`plugin.json` and the module are regular files in one directory. Unknown members are refused.

| Member | Meaning |
|---|---|
| `apiVersion`, `kind` | `contractlens.io/v1`, `AdapterPlugin` |
| `abiVersion` | `1` |
| `name` | `[a-z][a-z0-9_-]{0,63}`, the same name as in the project file |
| `version`, `license` | the plugin version and its SPDX licence identifier |
| `capabilities` | `["runtime-adapter"]` |
| `wasm` | file name of the module (at most 16 MiB) |
| `operations` | by name: `input` and `output` as canonical types, optional `description` |
| `conformance` | file name of the test cases (see below) |

Types are the canonical schema types (`bool`, `int`, `decimal`, `string`, `enum`, `identifier`,
`timestamp`, `date`, `record`, `vector`). `opaque` and `ref` are refused, because the host could not
check such values.

### ABI version 1

| Export | Signature | Meaning |
|---|---|---|
| `memory` | one 32-bit memory | |
| `cl_alloc` | `(len: i32) -> i32` | pointer to `len` writable bytes |
| `cl_adapter_info` | `() -> i64` | `{"abiVersion", "name", "version", "operations"}` |
| `cl_adapter_call` | `(ptr: i32, len: i32) -> i64` | runs one operation |

An `i64` result packs `ptr << 32 | len` of UTF-8 JSON. `cl_adapter_info` must agree with
`plugin.json`. That way the module digest also covers the name, version and contracts, and an edited
manifest is refused.

`cl_adapter_call` receives `{"abiVersion": 1, "operation": "...", "input": ...}` and returns exactly one
of `{"ok": <value>}` and `{"error": {"code": "...", "message": "..."}}`. The code matches
`[A-Z][A-Z0-9_]{0,63}`. Decimals are exact JSON numbers; do not read them as floating point.

Operations must be pure. Every call gets a new instance, calls may be repeated, and their order is not
defined.

### Limits and errors

| Limit | Value |
|---|---|
| Fuel per call | 200 000 000 |
| Memory | 32 MiB |
| Time per call | 1 s |
| Request and result | 1 MiB each |
| Time of all calls of one verification or test | 60 s |

| Code | Meaning |
|---|---|
| `E_PLUGIN_DENIED` | not installed, not granted, or no such operation |
| `E_PLUGIN_MISMATCH` | another digest, version or ABI version than the pinned one |
| `E_PLUGIN_INPUT` | the operand is outside the declared input type; the plugin was not called |
| `E_PLUGIN_FAILED` | the plugin refused the value (its code is in the message) or crashed |
| `E_PLUGIN_RESULT` | malformed, oversized or ill-typed result |
| `E_PLUGIN_LIMIT` | fuel, memory, time or request size |
| `E_PLUGIN_CANCELLED` | the verification was cancelled |

## Contract suite

```
contractlens plugin test plugins/gtin
```

The suite needs only the plugin directory and works for both kinds of plugins. It exits 0 when every
check passes and 3 when one fails; `--json` prints the report. `--digest` tests against the digest you
intend to pin.

The `conformance` file holds your own cases. Every operation needs a case with `expect`, and the plugin
needs at least one case it refuses:

```json
{"cases": [
  {"name": "GTIN-13", "operation": "normalize", "input": "4006381333931", "expect": "04006381333931"},
  {"name": "wrong check digit", "operation": "normalize", "input": "4006381333932", "expectError": "GTIN_CHECK"}
]}
```

A schema-import plugin uses `text` with `expectEntities` (the entity names) or with `expectError` (a part
of the message).

| Check | What it shows |
|---|---|
| `load`, `cases` | the plugin loads under its pin; the cases cover it |
| `capability_denied` | refused without a grant and with an unknown capability |
| `digest_mismatch`, `version_mismatch` | refused unpinned, with a changed module, another version or another ABI version |
| `normal`, `refused_input` | your cases; an operand outside the contract never reaches the plugin |
| `malformed_request` | broken requests get a typed error instead of a crash |
| `timeout`, `cancel` | the call stops, and the next call gives the normal answer |
| `retry_idempotent` | repeated calls give the same answer |
| `malformed_result`, `oversized_result` | such results are refused and not used |
| `cleanup` | no instance or memory is left |

For endless loops and broken results the suite puts a small misbehaving module behind your plugin's
contract, so these checks exercise the host that will run your plugin. Passing the suite shows that the
plugin keeps the contract. It does not show that an operation computes the right thing.
