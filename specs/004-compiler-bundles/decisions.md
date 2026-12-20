# Decisions: WASM runtime, wrappers and signed bundles

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- **Sandbox engine**: the Rust host and the plugin sandbox run on Wasmtime with fuel, epoch
  interruption (10 ms ticks) and a memory `ResourceLimiter`, no WASI and no imports; see
  [ADR-0003](../../docs/adr/0003-wasm-backend.md) (proposed).
- **ABI version**: `cl_info().abiVersion` = `abi::ABI_VERSION` (1); every host refuses another
  version, the wrappers also another IR digest. Contract: `docs/guides/artifact-abi.md`.
- **Self-test before writing**: `compile`/`generate`, bundle export and the server compile job run
  the WASM-vs-interpreter differential (generated, mutated, raw-byte, witness and lens snapshot
  cases) and write or publish nothing on a mismatch (UNSUPPORTED, exit 4). The record
  `{differential: {backend, cases, mismatches, seed}}` goes into `contractlens-artifact.json` and
  the bundle manifest.
- **`contractlens test` without the WASM backend** is INCONCLUSIVE (exit 4) unless
  `--interpreter-only`; `CONTRACTLENS_RUNTIME_WASM=off` disables the backend explicitly.
- **Typed host failures**: limits are `E_LIMIT` (CLI/server `RESOURCE_LIMIT`), traps `E_TRAP`, ABI
  violations `E_ABI` (`UNSUPPORTED`); an IR above the 256 KiB blob is `PatchError::TooLarge`
  (`RESOURCE_LIMIT`, exit 4).
- **Generated packages ship their tests**: a corpus of synthetic inputs with the interpreter's
  envelopes, replayed by `python -m unittest` / `node --test`. User fixture values are never
  embedded. Package versions are `<compiler>+ir.<12 hex of the IR digest>`.
- **Proof status in wrappers**: `PROOF_STATUS`/`VERIFIED_RESULT` and "UNVERIFIED build" docstrings
  are a generation-time snapshot; the WASM bytes do not depend on them.
- **Complement store**: the packages never write a store; store-backed helpers return a
  `ComplementUpdatePlan` and always pass `expectedVersion`; an expired TTL yields a delete plan
  (examples/lens-complement, Demo D).
- **Fixture files**: `format`, `pinnedIrDigest`, `verifiedResult` and per-fixture `kind`
  (forward, backward, roundtrip, lens_put_get, invariant). A pin that differs from the mapping's
  IR is stale (exit 4); old comment-only files are read with a warning and their comment pin is
  honoured.
- **Bundle manifest v1** (`schemas/bundle/manifest.v1.json`) is validated before anything else is
  parsed. User fixtures are recorded by digest and count only; schema IR files keep declared
  `default` values (owner decision pending on whether defaults count as sample data).
- **Signer trust**: `signedBy` only for trusted keys; a valid signature by another key is
  `untrustedSigner` ("signature valid, signer NOT trusted").
- **Runtime pin**: release images bake `CONTRACTLENS_RUNTIME_SHA256` and build with
  `require-runtime-pin`, so an unpinned or different runtime is refused; `doctor` shows the pin.
