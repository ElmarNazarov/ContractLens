# Artifact ABI (version 1)

A ContractLens artifact (`wasm/mapping.wasm`) is the audited runtime module
(`crates/wasm-runtime`, `wasm32-unknown-unknown`) with the mapping's canonical IR patched into its
IR blob. No transformation code is generated per mapping. This page is the contract between the
module and every host: the Rust host (`crates/compile/src/host.rs`), the generated Python package
(wasmtime) and the generated ES module (Node.js WebAssembly). The constants live in
`crates/compile/src/abi.rs`; ADR-0003 explains the sandbox.

## Exports

| Export | Signature | Input JSON | Result |
| --- | --- | --- | --- |
| `memory` | one 32-bit memory, maximum 1024 pages declared | | |
| `cl_alloc` | `(len: i32) -> i32` | | pointer to `len` writable bytes |
| `cl_free` | `(ptr: i32, len: i32)` | | |
| `cl_forward` | `(ptr, len) -> i64` | source value | envelope with the target |
| `cl_backward` | `(ptr, len) -> i64` | `{"target": ...}` | envelope with the source (bijective only) |
| `cl_lens_get` | `(ptr, len) -> i64` | `{"source", "version", "createdAt"}` | `{"ok": {"view", "snapshot"}}` |
| `cl_lens_put` | `(ptr, len) -> i64` | `{"view", "snapshot", "expectedVersion"?, "now"?}` | envelope with the source |
| `cl_info` | `() -> i64` | | `{"abiVersion", "irDigest", "semantics", "mode", "hasInverse", "irBytes"}`, or an `E_RUNTIME` envelope for an unpatched runtime |
| `cl_oom` | `() -> i32` | | `1` if an allocation was refused since instantiation |

Calls pass UTF-8 JSON: the host obtains `len` bytes from `cl_alloc`, copies the input, and calls
the export with `(ptr, len)`. The `i64` result packs `ptr << 32 | len` of the UTF-8 JSON result.
A host must check that the result lies inside the guest memory and within the memory limit before
reading it (`E_ABI` otherwise). Each call runs in a fresh instance; no state survives a call.

## Envelopes

Success: `{"ok": value}`. Failure: `{"error": {"code", "at", "message"}}`, where `at` is a JSON
pointer into the input (empty for the whole input). Decimals are exact JSON numbers (scaled
integers inside); integers are signed 64-bit; missing members stay missing and `null` stays
`null`. Hosts compare envelopes as JSON values (members by name, not byte order).

Wrapper conventions:

- Python: `int` and `decimal.Decimal` in and out, sent as exact JSON numbers; errors raise
  `ContractLensError(code, at, message)`.
- JS: integers accept a safe `number`, a `bigint` or a decimal-digit string and come back as a
  `number` up to 2^53 - 1, as a decimal string beyond; decimals are exact strings. An unsafe JS
  number is refused with `E_DOMAIN`. Errors throw `ContractLensError` (`code`, `at`, `detail`).

## Lens snapshots

`cl_lens_get` returns an opaque snapshot token (canonical JSON) bound to the IR digest, the entity
key, a version, its creation time and an integrity hash. `cl_lens_put` checks, in order: mapping
revision (`E_COMPLEMENT_STALE`), integrity (`E_COMPLEMENT_TAMPERED`), `expectedVersion` when given
(`E_COMPLEMENT_STALE`), `now` present when a TTL is declared (`E_INPUT` at `/now`), expiry
(`E_COMPLEMENT_EXPIRED`), and that the rebuilt source has the snapshot's key
(`E_COMPLEMENT_STALE`). A missing snapshot is `E_COMPLEMENT_MISSING`, a malformed one
`E_COMPLEMENT_INVALID`. Generated store helpers always pass `expectedVersion` and the current time,
and report a lost compare-and-set as `E_COMPLEMENT_CONFLICT` (host side).

## Limits

| Limit | Value | Rust host | Python | Node |
| --- | --- | --- | --- | --- |
| Memory | 64 MiB (1024 pages) | declared maximum + `ResourceLimiter` | declared maximum + `Store.set_limits` | declared maximum (engine) |
| Fuel | 2 000 000 000 | `Store::set_fuel` | `Store.set_fuel` (`FUEL`) | none (time limit only) |
| Wall clock | 10 s | epoch interruption, 10 ms ticks | epoch interruption (`TIMEOUT_S`) | worker terminated after `LIMITS.timeoutMs` |
| Input size | 64 MiB | refused before the call | refused before the call | refused before the call |
| IR size | 256 KiB canonical JSON | `PatchError::TooLarge` at compile time (CLI/server: `RESOURCE_LIMIT`, exit 4) | | |

Every limit is reported as `E_LIMIT`; any other trap as `E_TRAP`. A module that imports anything,
reports another `abiVersion`, or (wrappers) another `irDigest` than the package was generated for is
refused with `E_ABI` before it runs.

## Error catalog

The interpreter, the runtime module and the hosts emit only these codes (a test scans their
sources against `abi::ERROR_CODES`).

| Code | Meaning |
| --- | --- |
| `E_INPUT` | input is not valid UTF-8 JSON, or a required envelope member is missing or malformed |
| `E_DOMAIN` | input violates the source schema/domain (type, bounds, enum, length, presence, nullability, closed record) |
| `E_UNSUPPORTED` | input reaches a construct the runtime does not support (opaque or unresolved type) |
| `E_MISSING` | an operand is missing (absent key) |
| `E_NULL` | an operand is null |
| `E_OVERFLOW` | an integer result leaves the signed 64-bit range |
| `E_INEXACT` | an exact conversion or rescale would lose digits |
| `E_CAST` | an exact cast is not possible |
| `E_PARSE` | a string is not a valid integer or timestamp |
| `E_INDEX` | a list index is out of range |
| `E_SPLIT` | a split does not produce the declared number of parts |
| `E_ENUM_UNCOVERED` | an enum value has no case in map_enum |
| `E_JOIN_BOUND` | a join or lookup found more matches than its declared bound |
| `E_TYPE` | an operation received a value of the wrong kind |
| `E_INTERNAL` | an interpreter invariant failed (bug; report it) |
| `E_TARGET_INVALID` | the result violates the target schema |
| `E_NO_INVERSE` | the mapping has no verified inverse |
| `E_INVERSE_DOMAIN` | the inverse result violates the source schema |
| `E_NO_COMPLEMENT` | the mapping retains no complement |
| `E_COMPLEMENT_MISSING` | no complement snapshot was given; the source cannot be reconstructed |
| `E_COMPLEMENT_STALE` | the snapshot belongs to another mapping revision, version or entity |
| `E_COMPLEMENT_TAMPERED` | the snapshot integrity hash does not match |
| `E_COMPLEMENT_EXPIRED` | the snapshot exceeded its retention TTL |
| `E_COMPLEMENT_INVALID` | the snapshot is malformed |
| `E_COMPLEMENT_UNBOUND` | a raw complement was given where a bound snapshot is required |
| `E_COMPLEMENT_CONFLICT` | wrapper store: the compare-and-set precondition failed (concurrent update) |
| `E_RUNTIME` | the runtime module has no (valid) transform IR patched in |
| `E_LIMIT` | a fuel, memory, time or input-size limit stopped the call |
| `E_PLUGIN_CANCELLED` | a plugin operation was cancelled |
| `E_PLUGIN_DENIED` | the plugin operation is not installed, granted or declared; artifacts never contain one |
| `E_PLUGIN_FAILED` | the plugin operation refused the value or crashed |
| `E_PLUGIN_INPUT` | the operand is outside the plugin operation's declared input type |
| `E_PLUGIN_LIMIT` | a plugin operation exceeded its fuel, memory, time or size limit |
| `E_PLUGIN_MISMATCH` | the installed plugin is not the pinned one |
| `E_PLUGIN_RESULT` | the plugin returned a malformed, oversized or ill-typed result |
| `E_IR_INVALID` | the IR failed structural validation |
| `E_CANCELLED` | the caller cancelled the call |
| `E_TRAP` | the guest trapped for another reason |
| `E_ABI` | the module violates the artifact ABI (imports, exports, ABI version, IR digest, result bounds) |

The CLI and server map host failures to the error codes of spec §17.1: `E_LIMIT` to
`RESOURCE_LIMIT`, `E_TRAP`/`E_ABI` to `UNSUPPORTED` (both exit 4). A WASM/interpreter mismatch in a
self-test refuses to write or publish anything (`UNSUPPORTED`, exit 4).

## Compatibility matrix

| ABI | Runtime (`crates/wasm-runtime`) | Rust host | Python package | JS package |
| --- | --- | --- | --- | --- |
| 1 | 0.1.x (reports `abiVersion: 1`, exports `cl_oom`) | refuses any other `abiVersion` | `ABI_VERSION = 1`, checked at first use | `ABI_VERSION = 1`, checked at first call |

Modules built before `abiVersion` existed report none and are refused. Bump `ABI_VERSION` on any
incompatible change of exports, envelopes, limits or snapshot format, and add a row here.

## Package metadata

Generated packages carry `ABI_VERSION`, `IR_DIGEST`, `SEMANTICS`, `PACKAGE_VERSION`
(`<compiler>+ir.<first 12 hex of the IR digest>`, deterministic), `PROOF_STATUS`
(`verified`/`unverified`) and `VERIFIED_RESULT`. Unverified builds say "UNVERIFIED build" in their
docstrings and package description; the WASM bytes do not depend on the proof status. The status
is a snapshot from generation time: `contractlens gate` and `contractlens-artifact.json` are
authoritative.

Each package ships its tests: `tests/test_corpus.py` (`python -m unittest discover -s tests`) and
`test/corpus.test.mjs` (`node --test test/`) replay a corpus of synthetic inputs (legal samples,
rule-derived edges, invalid payloads, validated witness inputs) against the interpreter's
envelopes recorded at compile time. User fixture values are never embedded.

Allowed imports of the generated code: Python `__future__`, `dataclasses`, `decimal`, `hashlib`,
`importlib`, `json`, `threading`, `time`, `typing`, `wasmtime`; JS `node:crypto`, `node:fs`,
`node:worker_threads`. The module itself has zero imports.
