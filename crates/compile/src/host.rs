//! Sandboxed execution of WASM guests (artifacts and schema-import plugins) with Wasmtime
//! (CL-FR-28, CL-NFR-13, ADR-0003): only import-free modules run (no WASI, no host functions),
//! every call is metered by fuel, interrupted by an epoch deadline (wall clock) and bounded by
//! a memory `ResourceLimiter`. Each call gets a fresh store and instance, so no guest state, and
//! no damage left by an earlier trap, carries over between calls.
//!
//! Failures are typed ([`HostError`]) with the same codes the generated wrappers use:
//! `E_LIMIT` (fuel, memory, time or input size), `E_TRAP` (any other guest trap) and `E_ABI`
//! (the module does not satisfy the artifact ABI: imports, missing exports, ABI version,
//! malformed result).
use crate::abi::ABI_VERSION;
use serde_json::Value as J;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use wasmtime::{Config, Engine, Instance, Module, ResourceLimiter, Store, Trap, UpdateDeadline};

/// Epoch tick of the shared engine: wall-clock deadlines have this granularity.
const TICK: Duration = Duration::from_millis(10);
/// Table elements a guest may grow to (the Rust runtime uses one small function table).
const MAX_TABLE_ELEMENTS: usize = 100_000;

#[derive(Clone, Debug)]
pub struct Limits {
    /// Fuel per call (roughly one unit per executed WebAssembly instruction).
    pub fuel: u64,
    /// Linear-memory ceiling; also the largest accepted input.
    pub memory_bytes: usize,
    /// Wall-clock budget per call in milliseconds (epoch interruption).
    pub timeout_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            fuel: 2_000_000_000,
            memory_bytes: 64 * 1024 * 1024,
            timeout_ms: 10_000,
        }
    }
}

/// Which resource a guest exhausted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    Fuel,
    Memory,
    Time,
    Input,
}

impl LimitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LimitKind::Fuel => "fuel",
            LimitKind::Memory => "memory",
            LimitKind::Time => "time",
            LimitKind::Input => "input",
        }
    }
}

/// A typed guest failure. Typed runtime errors of the mapping itself (`E_DOMAIN`, ...) are not
/// host errors: they come back inside the `{"error": ...}` envelope.
#[derive(Clone, Debug, PartialEq)]
pub enum HostError {
    /// A resource cap was hit (`E_LIMIT`); the call was stopped, the host is unaffected.
    Limit { kind: LimitKind, message: String },
    /// The guest trapped for another reason (`E_TRAP`).
    Trap(String),
    /// The module violates the artifact ABI or the sandbox rules (`E_ABI`).
    Abi(String),
    /// The caller cancelled the call (`E_CANCELLED`); checked at every epoch tick.
    Cancelled,
}

impl HostError {
    pub fn code(&self) -> &'static str {
        match self {
            HostError::Limit { .. } => "E_LIMIT",
            HostError::Trap(_) => "E_TRAP",
            HostError::Abi(_) => "E_ABI",
            HostError::Cancelled => "E_CANCELLED",
        }
    }
    pub fn is_limit(&self) -> bool {
        matches!(self, HostError::Limit { .. })
    }
    fn limit(kind: LimitKind, message: impl Into<String>) -> Self {
        HostError::Limit {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostError::Limit { kind, message } => {
                write!(f, "E_LIMIT ({} limit): {message}", kind.as_str())
            }
            HostError::Trap(m) => write!(f, "E_TRAP: guest trapped: {m}"),
            HostError::Abi(m) => write!(f, "E_ABI: {m}"),
            HostError::Cancelled => write!(f, "E_CANCELLED: the call was cancelled"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<HostError> for String {
    fn from(e: HostError) -> String {
        e.to_string()
    }
}

/// The process-wide engine: fuel metering and epoch interruption on, NaN canonicalization for
/// deterministic floats, no WASI. A background thread advances the epoch every [`TICK`].
fn engine() -> Result<&'static Engine, HostError> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let mut cfg = Config::new();
            cfg.consume_fuel(true);
            cfg.epoch_interruption(true);
            cfg.cranelift_nan_canonicalization(true);
            let e = Engine::new(&cfg).map_err(|e| e.to_string())?;
            let ticker = e.clone();
            std::thread::Builder::new()
                .name("contractlens-epoch".into())
                .spawn(move || {
                    loop {
                        std::thread::sleep(TICK);
                        ticker.increment_epoch();
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok(e)
        })
        .as_ref()
        .map_err(|e| HostError::Abi(format!("cannot start the WebAssembly engine: {e}")))
}

/// Compiled modules kept per process, by SHA-256 of their bytes (compile + self-test and
/// repeated test runs load the same artifact; Cranelift compilation dominates load time).
const MODULE_CACHE: usize = 8;

/// Compile a guest module and refuse it unless it is import-free.
pub fn compile(wasm: &[u8]) -> Result<Module, HostError> {
    static CACHE: std::sync::Mutex<Vec<(String, Module)>> = std::sync::Mutex::new(Vec::new());
    let digest = contractlens_core::digest::sha256(wasm);
    if let Ok(c) = CACHE.lock()
        && let Some((_, m)) = c.iter().find(|(d, _)| *d == digest)
    {
        return Ok(m.clone());
    }
    let module = Module::new(engine()?, wasm)
        .map_err(|e| HostError::Abi(format!("not a valid WebAssembly module: {e}")))?;
    if module.imports().len() != 0 {
        let names: Vec<String> = module
            .imports()
            .map(|i| format!("{}.{}", i.module(), i.name()))
            .collect();
        return Err(HostError::Abi(format!(
            "module imports host functions ({}); only import-free modules are executed",
            names.join(", ")
        )));
    }
    if let Ok(mut c) = CACHE.lock() {
        if c.len() >= MODULE_CACHE {
            c.remove(0);
        }
        c.push((digest, module.clone()));
    }
    Ok(module)
}

thread_local! {
    static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Guest instances alive on this thread. Each call owns its instance and memory, so this is zero
/// whenever no call is running, whatever way the last one ended.
pub fn live_instances() -> usize {
    LIVE.with(|l| l.get())
}

struct Guard {
    memory_limit: usize,
    memory_denied: bool,
    /// Epoch ticks left before the wall-clock budget is exhausted.
    ticks_left: u64,
    cancel: Option<Arc<AtomicBool>>,
    cancelled: bool,
}

impl Drop for Guard {
    fn drop(&mut self) {
        LIVE.with(|l| l.set(l.get() - 1));
    }
}

impl ResourceLimiter for Guard {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        // Artifacts declare the memory cap as their maximum, so growth past it fails in the
        // engine whatever this returns: record it as the memory limit either way.
        if desired > self.memory_limit || maximum.is_some_and(|m| desired > m) {
            self.memory_denied = true;
            return Ok(false);
        }
        Ok(true)
    }
    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= MAX_TABLE_ELEMENTS)
    }
    fn instances(&self) -> usize {
        1
    }
    fn tables(&self) -> usize {
        4
    }
    fn memories(&self) -> usize {
        1
    }
}

fn classify(store: &Store<Guard>, e: wasmtime::Error, limits: &Limits) -> HostError {
    match e.downcast_ref::<Trap>() {
        Some(Trap::Interrupt) if store.data().cancelled => HostError::Cancelled,
        Some(Trap::OutOfFuel) => HostError::limit(
            LimitKind::Fuel,
            format!("fuel budget {} exhausted", limits.fuel),
        ),
        Some(Trap::Interrupt) => HostError::limit(
            LimitKind::Time,
            format!("call exceeded {} ms", limits.timeout_ms),
        ),
        // A refused memory.grow surfaces as an allocation failure, which the runtime turns
        // into an abort (unreachable) or the instantiation fails: either way the cause is the
        // memory cap.
        _ if store.data().memory_denied => HostError::limit(
            LimitKind::Memory,
            format!(
                "guest needed more than {} bytes of memory",
                limits.memory_bytes
            ),
        ),
        Some(t) => HostError::Trap(t.to_string()),
        None => HostError::Trap(format!("{e:#}")),
    }
}

/// Run one export of `module` in a fresh sandboxed instance and return the bytes of its packed
/// `ptr << 32 | len` result. With `input`, the bytes are copied into guest memory obtained from
/// `cl_alloc` and the export is called as `(ptr, len)`; without, it takes no arguments.
pub fn run_export(
    module: &Module,
    limits: &Limits,
    export: &str,
    input: Option<&[u8]>,
) -> Result<Vec<u8>, HostError> {
    run_export_cancellable(module, limits, export, input, None)
}

/// [`run_export`] with a cancellation flag: setting it stops the guest at the next epoch tick
/// ([`TICK`]) with [`HostError::Cancelled`]; a flag already set refuses the call.
pub fn run_export_cancellable(
    module: &Module,
    limits: &Limits,
    export: &str,
    input: Option<&[u8]>,
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<Vec<u8>, HostError> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(HostError::Cancelled);
    }
    if let Some(b) = input
        && (b.len() > limits.memory_bytes || u32::try_from(b.len()).is_err())
    {
        return Err(HostError::limit(
            LimitKind::Input,
            format!(
                "input of {} bytes exceeds the memory limit of {} bytes",
                b.len(),
                limits.memory_bytes
            ),
        ));
    }
    LIVE.with(|l| l.set(l.get() + 1));
    let mut store = Store::new(
        module.engine(),
        Guard {
            memory_limit: limits.memory_bytes,
            memory_denied: false,
            ticks_left: limits.timeout_ms.div_ceil(TICK.as_millis() as u64).max(1),
            cancel: cancel.cloned(),
            cancelled: false,
        },
    );
    store.limiter(|g| g);
    store
        .set_fuel(limits.fuel)
        .map_err(|e| HostError::Abi(e.to_string()))?;
    // One tick at a time: every tick checks the cancellation flag, then the time budget.
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(|mut s| {
        let g = s.data_mut();
        if g.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            g.cancelled = true;
            return Ok(UpdateDeadline::Interrupt);
        }
        if g.ticks_left == 0 {
            return Ok(UpdateDeadline::Interrupt);
        }
        g.ticks_left -= 1;
        Ok(UpdateDeadline::Continue(1))
    });
    let inst = Instance::new(&mut store, module, &[]).map_err(|e| classify(&store, e, limits))?;
    let memory = inst
        .get_memory(&mut store, "memory")
        .ok_or_else(|| HostError::Abi("module exports no memory".into()))?;
    let abi = |what: &str, e: wasmtime::Error| HostError::Abi(format!("{what}: {e}"));
    let packed = match input {
        Some(bytes) => {
            let alloc = inst
                .get_typed_func::<u32, u32>(&mut store, "cl_alloc")
                .map_err(|e| abi("export cl_alloc", e))?;
            let f = inst
                .get_typed_func::<(u32, u32), u64>(&mut store, export)
                .map_err(|e| abi(&format!("export {export}"), e))?;
            let len = bytes.len() as u32;
            let ptr = alloc
                .call(&mut store, len)
                .map_err(|e| classify(&store, e, limits))?;
            memory.write(&mut store, ptr as usize, bytes).map_err(|_| {
                HostError::Abi(format!(
                    "cl_alloc returned {ptr}, which cannot hold {len} input bytes"
                ))
            })?;
            f.call(&mut store, (ptr, len))
                .map_err(|e| classify(&store, e, limits))?
        }
        None => inst
            .get_typed_func::<(), u64>(&mut store, export)
            .map_err(|e| abi(&format!("export {export}"), e))?
            .call(&mut store, ())
            .map_err(|e| classify(&store, e, limits))?,
    };
    let (p, n) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
    // The packed pointer and length come from the guest: bound them by the memory limit and
    // the guest's actual memory before copying anything out.
    let data = memory.data(&store);
    match p.checked_add(n) {
        Some(end) if n <= limits.memory_bytes && end <= data.len() => Ok(data[p..end].to_vec()),
        _ => Err(HostError::Abi(format!(
            "result ({n} bytes at {p}) lies outside the guest memory or exceeds the memory limit"
        ))),
    }
}

/// A compiled mapping artifact (patched runtime module) and the limits it runs under.
pub struct Artifact {
    module: Module,
    limits: Limits,
}

impl Artifact {
    /// Compile `wasm`, refuse import-bearing modules and check the artifact ABI version reported
    /// by `cl_info`. An unpatched runtime (whose `cl_info` reports `E_RUNTIME`) still loads: its
    /// calls return that typed error instead of guessing.
    pub fn load(wasm: &[u8], limits: &Limits) -> Result<Artifact, HostError> {
        let a = Artifact {
            module: compile(wasm)?,
            limits: limits.clone(),
        };
        let info = a.info()?;
        if info.get("error").is_none() {
            let v = info.get("abiVersion").and_then(J::as_u64);
            if v != Some(u64::from(ABI_VERSION)) {
                return Err(HostError::Abi(format!(
                    "artifact ABI version {} is not supported (this host implements version {ABI_VERSION})",
                    v.map(|v| v.to_string()).unwrap_or_else(|| "none".into())
                )));
            }
        }
        Ok(a)
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    fn json(&self, export: &str, input: Option<&[u8]>) -> Result<J, HostError> {
        let out = run_export(&self.module, &self.limits, export, input)?;
        serde_json::from_slice(&out)
            .map_err(|e| HostError::Abi(format!("{export} result is not JSON: {e}")))
    }

    fn call(&self, export: &str, input: &J) -> Result<J, HostError> {
        let bytes = serde_json::to_vec(input).map_err(|e| HostError::Abi(format!("input: {e}")))?;
        self.json(export, Some(&bytes))
    }

    /// `{"ok": ...}` or `{"error": {...}}` envelope.
    pub fn forward(&self, input: &J) -> Result<J, HostError> {
        self.call("cl_forward", input)
    }

    /// Forward on raw input bytes (not necessarily valid JSON or UTF-8): the guest parses them
    /// itself, so malformed input must come back as the typed `E_INPUT` envelope.
    pub fn forward_bytes(&self, input: &[u8]) -> Result<J, HostError> {
        self.json("cl_forward", Some(input))
    }

    pub fn backward(&self, target: &J, complement: Option<&J>) -> Result<J, HostError> {
        self.call(
            "cl_backward",
            &serde_json::json!({"target": target, "complement": complement}),
        )
    }

    /// Lens get: `{"ok": {"view", "snapshot"}}` envelope.
    pub fn lens_get(&self, source: &J, version: u64, created_at: i64) -> Result<J, HostError> {
        self.call(
            "cl_lens_get",
            &serde_json::json!({"source": source, "version": version, "createdAt": created_at}),
        )
    }

    /// Lens put: `{"ok": source}` envelope. `snapshot` is the token from [`Artifact::lens_get`].
    pub fn lens_put(
        &self,
        view: &J,
        snapshot: Option<&J>,
        expected_version: Option<u64>,
        now: Option<i64>,
    ) -> Result<J, HostError> {
        self.call(
            "cl_lens_put",
            &serde_json::json!({"view": view, "snapshot": snapshot, "expectedVersion": expected_version, "now": now}),
        )
    }

    /// Run one differential case ([`crate::corpus::BackendCase`]): `func` is `forward`,
    /// `backward`, `lens_get` or `lens_put` and `input` the JSON the export receives.
    pub fn run_case(&self, func: &str, input: &J) -> Result<J, HostError> {
        match func {
            "forward" => self.call("cl_forward", input),
            "backward" => self.call("cl_backward", input),
            "lens_get" => self.call("cl_lens_get", input),
            "lens_put" => self.call("cl_lens_put", input),
            _ => Err(HostError::Abi(format!("unknown artifact function {func}"))),
        }
    }

    /// Raw lens payload, exactly as the ABI receives it (used by the differential tests).
    pub fn lens_call(&self, export: &str, payload: &J) -> Result<J, HostError> {
        match export {
            "cl_lens_get" | "cl_lens_put" => self.call(export, payload),
            _ => Err(HostError::Abi(format!("{export} is not a lens export"))),
        }
    }

    /// `{"abiVersion", "irDigest", "semantics", "mode", "hasInverse", "irBytes"}` or an error
    /// envelope.
    pub fn info(&self) -> Result<J, HostError> {
        self.json("cl_info", None)
    }
}
