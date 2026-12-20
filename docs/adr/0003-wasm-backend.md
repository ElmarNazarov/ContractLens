# ADR-0003: Wasmtime as the sandbox for artifacts and schema plugins

Status: proposed.

## Context

A compiled mapping is the audited runtime module (`crates/wasm-runtime`, built for
`wasm32-unknown-unknown`) with the canonical IR patched into its IR blob. The Rust host
(`crates/compile/src/host.rs`) runs it for `contractlens test`, the compile self-test, bundle
replay and the server; the same host runs schema import plugins (`crates/compile/src/plugin.rs`).
Generated Python wrappers run it with wasmtime-py, generated JS wrappers with Node's WebAssembly.

The host used wasmi (an interpreter) with fuel metering. It had no wall-clock limit, no
per-store memory limiter (only the module's declared maximum), and failures surfaced as strings,
so the CLI and server could not tell a resource limit from a broken module.

## Decision

The Rust host uses the `wasmtime` crate (Cranelift, `default-features = false`, features
`cranelift`, `runtime`, `std`; no WASI, no component model, no cache, no parallel compilation):

- **No imports.** A module that imports anything is refused before instantiation (`E_ABI`), in the
  host and in both generated wrappers.
- **Fuel** (`Config::consume_fuel`): every call gets `Limits::fuel` (2e9 by default); exhaustion is
  `HostError::Limit(Fuel)`.
- **Wall clock** (`Config::epoch_interruption`): one process-wide ticker thread increments the
  engine epoch every 10 ms; each call's deadline is `timeout_ms` (10 s) in ticks. Expiry is
  `HostError::Limit(Time)`. Python uses the same mechanism; Node terminates its worker thread.
- **Memory**: the artifact declares a 1024-page (64 MiB) maximum (`runtime::cap_memory`), and a
  `ResourceLimiter` refuses growth past `Limits::memory_bytes`, more than one instance, memory or
  4 tables, and tables above 100 000 elements. A refused growth is `HostError::Limit(Memory)`.
  Hosts without a limiter (Node) read the runtime's `cl_oom` export after a trap to type it.
- **Fresh store per call**: no state survives between calls; a trapped instance is discarded.
- **NaN canonicalization** on, so float results cannot depend on the host CPU.
- **Typed errors**: `HostError { Limit{kind}, Trap, Abi }` with codes `E_LIMIT`, `E_TRAP`, `E_ABI`
  (docs/guides/artifact-abi.md). The CLI and server map limits to `RESOURCE_LIMIT` and ABI
  violations or traps to `UNSUPPORTED` (exit 4); a self-test mismatch refuses to write or publish.
- Compiled modules are cached per process by SHA-256 of their bytes (8 entries); compilation of
  the 1.6 MB runtime dominates load time. Debug/test builds optimize the Cranelift crates
  (workspace `[profile.dev.package.*]`), which brings a module compile from ~12 s to ~1.3 s.

The plugin sandbox shares `host::compile` and `host::run_export`, so plugins get the same limits
and typed failures.

## Consequences

- One engine for artifacts and plugins, with real time limits. Parity with the interpreter is
  checked on every compile and test run (`run_tests`), not assumed.
- Wasmtime's JIT is a larger trusted base than an interpreter. We accept it for the time limit and
  limiter, keep the configuration minimal (no WASI, no imports, no host functions), and pin the
  version in `Cargo.lock`; upgrades are reviewed changes with the parity tests as gate.
- Wasmtime 51 needs Rust 1.97 or later (the dev image has 1.100).
- The ABI is versioned (`cl_info().abiVersion`, `abi::ABI_VERSION`); hosts refuse other versions.

## Alternatives

- **Keep wasmi**: no wall-clock interruption and no limiter; rejected.
- **wasmer**: comparable, but wasmtime-py is what the Python wrappers already use, so one engine
  family covers the Rust and Python hosts.
