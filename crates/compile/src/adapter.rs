//! Runtime-adapter plugins (CL-FR-35, spec §17.2): import-free WebAssembly modules that implement
//! typed, pure operations a mapping calls with `op: plugin`.
//!
//! Nothing is allowed by default. An adapter runs only when the operator declared it, pinned its
//! module digest and granted the `runtime-adapter` capability; the module can reach no host
//! function, every call gets a fresh instance with fuel, memory, time and size limits, and both
//! the operand and the result are checked against the operation's declared types. The module
//! itself reports its name, version and contracts (`cl_adapter_info`), so the module digest covers
//! them and an edited manifest cannot change what was pinned.
//!
//! An adapter never takes part in a proof: see `contractlens_verify::plugin_ops`.
use crate::host::{self, HostError, Limits};
use contractlens_core::interp::RtError;
use contractlens_core::plugin_op::{self, PluginCall, PluginHost, PluginUse};
use contractlens_core::schema::Ty;
use contractlens_core::value::{canonical_json, check_value, from_json_typed, to_json_typed};
use serde::{Deserialize, Serialize};
use serde_json::Value as J;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// Version of the adapter plugin ABI this host implements.
pub const ADAPTER_ABI_VERSION: u32 = 1;
pub const ADAPTER_KIND: &str = "AdapterPlugin";
/// The capability an adapter needs.
pub const RUNTIME_ADAPTER: &str = "runtime-adapter";
/// The capability a schema-import plugin needs.
pub const SCHEMA_IMPORT: &str = "schema-import";
/// Every capability this host knows. There is none for files, network, time or randomness.
pub const CAPABILITIES: &[&str] = &[RUNTIME_ADAPTER, SCHEMA_IMPORT];

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_MODULE_BYTES: u64 = 16 * 1024 * 1024;
/// Longest message a plugin may put into a typed error.
const MAX_MESSAGE_CHARS: usize = 400;

/// Typed input/output contract of one operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Operation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub input: Ty,
    pub output: Ty,
}

/// `plugin.json` of a runtime-adapter plugin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterManifest {
    pub api_version: String,
    pub kind: String,
    pub abi_version: u32,
    pub name: String,
    pub version: String,
    /// SPDX licence identifier.
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub capabilities: Vec<String>,
    pub wasm: String,
    pub operations: BTreeMap<String, Operation>,
    /// Test cases of the conformance suite (a file next to `plugin.json`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conformance: Option<String>,
}

/// What an operator allows: the pinned digest, optionally the version, and the capabilities.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Grant {
    pub digest: String,
    pub version: Option<String>,
    pub capabilities: Vec<String>,
}

impl Grant {
    pub fn new(digest: &str, capabilities: &[&str]) -> Grant {
        Grant {
            digest: digest.into(),
            version: None,
            capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
        }
    }
}

/// Why a plugin was refused or a call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdapterError {
    /// The manifest or module is not a usable plugin.
    Invalid(String),
    Unpinned(String),
    DigestMismatch(String),
    VersionMismatch(String),
    CapabilityDenied(String),
    /// The operand is outside the declared input type; the plugin was not called.
    Input(String),
    Limit(String),
    Cancelled,
    /// The plugin refused the value with its own error code.
    Refused {
        code: String,
        message: String,
    },
    Trap(String),
    /// Malformed, oversized or ill-typed result.
    Result(String),
}

impl AdapterError {
    /// Stable code; the `E_PLUGIN_*` ones are the runtime codes of `contractlens_core`.
    pub fn code(&self) -> &'static str {
        match self {
            AdapterError::Invalid(_) => "PLUGIN_INVALID",
            AdapterError::Unpinned(_) => "PLUGIN_UNPINNED",
            AdapterError::DigestMismatch(_) | AdapterError::VersionMismatch(_) => {
                "E_PLUGIN_MISMATCH"
            }
            AdapterError::CapabilityDenied(_) => "E_PLUGIN_DENIED",
            AdapterError::Input(_) => "E_PLUGIN_INPUT",
            AdapterError::Limit(_) => "E_PLUGIN_LIMIT",
            AdapterError::Cancelled => "E_PLUGIN_CANCELLED",
            AdapterError::Refused { .. } | AdapterError::Trap(_) => "E_PLUGIN_FAILED",
            AdapterError::Result(_) => "E_PLUGIN_RESULT",
        }
    }
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::Invalid(m)
            | AdapterError::Unpinned(m)
            | AdapterError::DigestMismatch(m)
            | AdapterError::VersionMismatch(m)
            | AdapterError::CapabilityDenied(m)
            | AdapterError::Input(m)
            | AdapterError::Limit(m)
            | AdapterError::Result(m) => f.write_str(m),
            AdapterError::Cancelled => f.write_str("the call was cancelled"),
            AdapterError::Refused { code, message } => write!(f, "{code}: {message}"),
            AdapterError::Trap(m) => write!(f, "the plugin crashed: {m}"),
        }
    }
}

impl std::error::Error for AdapterError {}

impl From<HostError> for AdapterError {
    fn from(e: HostError) -> Self {
        match e {
            HostError::Limit { .. } => AdapterError::Limit(e.to_string()),
            HostError::Trap(m) => AdapterError::Trap(m),
            HostError::Abi(m) => AdapterError::Result(m),
            HostError::Cancelled => AdapterError::Cancelled,
        }
    }
}

/// Limits of one adapter call and of all calls of one [`AdapterSet`].
#[derive(Clone, Debug)]
pub struct AdapterLimits {
    pub call: Limits,
    pub max_input_bytes: usize,
    pub max_result_bytes: usize,
    /// Wall-clock budget of all calls together.
    pub total_ms: u64,
}

impl Default for AdapterLimits {
    fn default() -> Self {
        AdapterLimits {
            call: Limits {
                fuel: 200_000_000,
                memory_bytes: 32 * 1024 * 1024,
                timeout_ms: 1_000,
            },
            max_input_bytes: 1024 * 1024,
            max_result_bytes: 1024 * 1024,
            total_ms: 60_000,
        }
    }
}

/// Normalise a pin to bare lowercase hex: both `<hex>` and `sha256:<hex>` are accepted.
pub(crate) fn pin_hex(pin: &str) -> String {
    let p = pin.trim().to_ascii_lowercase();
    p.strip_prefix("sha256:").map(String::from).unwrap_or(p)
}

/// Read a regular file inside `dir`, refusing paths, links out of the directory and large files.
pub(crate) fn read_beside(dir: &Path, name: &str, max: u64) -> Result<Vec<u8>, String> {
    if name.is_empty() || name.contains("..") || name.contains(['/', '\\', ':']) {
        return Err(format!("{name}: must be a file next to plugin.json"));
    }
    let path = dir.join(name);
    let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name}: not a regular file"));
    }
    if meta.len() > max {
        return Err(format!("{name}: {} bytes; the limit is {max}", meta.len()));
    }
    std::fs::read(&path).map_err(|e| format!("{name}: {e}"))
}

pub(crate) fn read_manifest(dir: &Path) -> Result<Vec<u8>, String> {
    read_beside(dir, "plugin.json", MAX_MANIFEST_BYTES)
}

pub(crate) fn read_module(dir: &Path, name: &str) -> Result<Vec<u8>, String> {
    read_beside(dir, name, MAX_MODULE_BYTES)
}

/// Check the operator's grant against what the plugin is and asks for.
pub(crate) fn check_grant(
    name: &str,
    version: &str,
    declared: &[String],
    digest: &str,
    grant: &Grant,
) -> Result<(), AdapterError> {
    if grant.digest.trim().is_empty() {
        return Err(AdapterError::Unpinned(format!(
            "plugin '{name}' is not pinned; add digest {digest} to the project file"
        )));
    }
    if pin_hex(digest) != pin_hex(&grant.digest) {
        return Err(AdapterError::DigestMismatch(format!(
            "plugin '{name}' module digest {digest} does not match the pinned digest {}",
            grant.digest
        )));
    }
    if let Some(v) = &grant.version
        && v != version
    {
        return Err(AdapterError::VersionMismatch(format!(
            "plugin '{name}' is version {version}, but version {v} is pinned"
        )));
    }
    for c in declared {
        if !CAPABILITIES.contains(&c.as_str()) {
            return Err(AdapterError::CapabilityDenied(format!(
                "plugin '{name}' asks for the capability '{c}', which this host does not offer"
            )));
        }
        if !grant.capabilities.contains(c) {
            return Err(AdapterError::CapabilityDenied(format!(
                "plugin '{name}' asks for the capability '{c}', which was not granted"
            )));
        }
    }
    Ok(())
}

impl AdapterManifest {
    pub fn parse(bytes: &[u8]) -> Result<AdapterManifest, AdapterError> {
        let invalid = |m: String| AdapterError::Invalid(format!("plugin.json: {m}"));
        let m: AdapterManifest =
            serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
        if m.api_version != "contractlens.io/v1" || m.kind != ADAPTER_KIND {
            return Err(invalid(format!(
                "not a contractlens.io/v1 {ADAPTER_KIND} manifest"
            )));
        }
        if m.abi_version != ADAPTER_ABI_VERSION {
            return Err(AdapterError::VersionMismatch(format!(
                "plugin '{}' uses adapter ABI version {}; this host implements version {ADAPTER_ABI_VERSION}",
                m.name, m.abi_version
            )));
        }
        if !m.capabilities.iter().any(|c| c == RUNTIME_ADAPTER) {
            return Err(invalid(format!("no {RUNTIME_ADAPTER} capability")));
        }
        if m.version.trim().is_empty() || m.license.trim().is_empty() {
            return Err(invalid("version and an SPDX license are required".into()));
        }
        if m.operations.is_empty() {
            return Err(invalid("no operations".into()));
        }
        for n in m.operations.keys().chain([&m.name]) {
            if !plugin_op::is_name(n) {
                return Err(invalid(format!(
                    "name '{n}' must match [a-z][a-z0-9_-]{{0,63}}"
                )));
            }
        }
        for (n, op) in &m.operations {
            for (what, ty) in [("input", &op.input), ("output", &op.output)] {
                check_type(ty).map_err(|e| invalid(format!("operation '{n}' {what}: {e}")))?;
            }
        }
        Ok(m)
    }
}

/// The same invariants plugin-imported schema types must satisfy, without opaque parts.
fn check_type(ty: &Ty) -> Result<(), String> {
    plugin_op::boundary_type(ty)?;
    match crate::plugin::type_problems(ty).into_iter().next() {
        Some(d) => Err(d.message),
        None => Ok(()),
    }
}

/// What `cl_adapter_info` reports.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    abi_version: u32,
    name: String,
    version: String,
    operations: BTreeMap<String, Operation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    #[serde(default, deserialize_with = "present")]
    ok: Option<J>,
    #[serde(default)]
    error: Option<Refusal>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    code: String,
    message: String,
}

/// Keeps an explicit `"ok": null` apart from a missing member.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<J>, D::Error> {
    J::deserialize(d).map(Some)
}

/// A verified, loaded runtime adapter. It holds no guest state: every call is a new instance.
#[derive(Clone)]
pub struct Adapter {
    pub manifest: AdapterManifest,
    /// `sha256:<hex>` of the module.
    pub digest: String,
    /// `sha256:<hex>` of `plugin.json`.
    pub manifest_digest: String,
    module: wasmtime::Module,
}

impl std::fmt::Debug for Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Adapter({} {})", self.manifest.name, self.digest)
    }
}

impl Adapter {
    /// Load `<dir>/plugin.json` and its module under an operator's grant.
    pub fn load(dir: &Path, grant: &Grant) -> Result<Adapter, AdapterError> {
        let manifest = read_manifest(dir).map_err(AdapterError::Invalid)?;
        let parsed = AdapterManifest::parse(&manifest)?;
        let wasm = read_module(dir, &parsed.wasm).map_err(AdapterError::Invalid)?;
        Self::from_parts(&manifest, &wasm, grant)
    }

    /// [`Adapter::load`] on bytes already read.
    pub fn from_parts(
        manifest: &[u8],
        wasm: &[u8],
        grant: &Grant,
    ) -> Result<Adapter, AdapterError> {
        let m = AdapterManifest::parse(manifest)?;
        let digest = contractlens_core::digest::sha256(wasm);
        // Nothing of an unpinned or ungranted module is compiled or run.
        check_grant(&m.name, &m.version, &m.capabilities, &digest, grant)?;
        let module = host::compile(wasm).map_err(|e| AdapterError::Invalid(e.to_string()))?;
        let a = Adapter {
            manifest: m,
            digest,
            manifest_digest: contractlens_core::digest::sha256(manifest),
            module,
        };
        a.check_info()?;
        Ok(a)
    }

    /// The same contract on another module, skipping the self-description: the conformance suite
    /// uses it to put hostile modules behind a plugin's own contract.
    pub(crate) fn with_module(&self, wasm: &[u8]) -> Result<Adapter, AdapterError> {
        Ok(Adapter {
            module: host::compile(wasm)?,
            digest: contractlens_core::digest::sha256(wasm),
            ..self.clone()
        })
    }

    /// The module must describe the same plugin as the manifest.
    fn check_info(&self) -> Result<(), AdapterError> {
        let l = AdapterLimits::default().call;
        let out = host::run_export(&self.module, &l, "cl_adapter_info", None)
            .map_err(|e| AdapterError::Invalid(format!("cl_adapter_info: {e}")))?;
        let info: Info = serde_json::from_slice(&out)
            .map_err(|e| AdapterError::Invalid(format!("cl_adapter_info: {e}")))?;
        let m = &self.manifest;
        if info.abi_version != m.abi_version {
            return Err(AdapterError::VersionMismatch(format!(
                "the module of plugin '{}' reports adapter ABI version {}, its manifest version {}",
                m.name, info.abi_version, m.abi_version
            )));
        }
        if (&info.name, &info.version) != (&m.name, &m.version) {
            return Err(AdapterError::VersionMismatch(format!(
                "plugin.json describes {} {}, but the module is {} {}",
                m.name, m.version, info.name, info.version
            )));
        }
        let contract = |ops: &BTreeMap<String, Operation>| {
            ops.iter()
                .map(|(n, o)| (n.clone(), (o.input.clone(), o.output.clone())))
                .collect::<BTreeMap<_, _>>()
        };
        if contract(&info.operations) != contract(&m.operations) {
            return Err(AdapterError::VersionMismatch(format!(
                "the operation contracts of plugin '{}' differ between plugin.json and the module",
                m.name
            )));
        }
        Ok(())
    }

    /// Check that a mapping's use of an operation fits its declared contract.
    pub fn check_use(&self, u: &PluginUse<'_>) -> Result<(), AdapterError> {
        let op = self.operation(u.call.operation)?;
        if op.input.kind_name() != u.input.kind_name()
            && !(op.input.is_stringy() && u.input.is_stringy())
            && !matches!((&op.input, u.input), (Ty::Decimal { .. }, Ty::Int { .. }))
        {
            return Err(AdapterError::Input(format!(
                "operation '{}' takes {}, the mapping passes {}",
                u.call.operation,
                op.input.kind_name(),
                u.input.kind_name()
            )));
        }
        if &op.output != u.output {
            return Err(AdapterError::Result(format!(
                "operation '{}' returns {}; write exactly this type in `returns`",
                u.call.operation,
                canonical_json(&serde_json::to_value(&op.output).expect("type"))
            )));
        }
        Ok(())
    }

    fn operation(&self, name: &str) -> Result<&Operation, AdapterError> {
        self.manifest.operations.get(name).ok_or_else(|| {
            AdapterError::CapabilityDenied(format!(
                "plugin '{}' declares no operation '{name}'",
                self.manifest.name
            ))
        })
    }

    /// Run one operation. The result has been checked against the declared output type.
    pub fn call(
        &self,
        operation: &str,
        input: &J,
        limits: &AdapterLimits,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<J, AdapterError> {
        let op = self.operation(operation)?;
        let value = from_json_typed(input, &op.input, "")
            .map_err(|e| AdapterError::Input(format!("operand refused: {}", at_message(&e))))?;
        let request = serde_json::to_vec(&serde_json::json!({
            "abiVersion": ADAPTER_ABI_VERSION, "operation": operation,
            "input": to_json_typed(&value, &op.input)}))
        .map_err(|e| AdapterError::Input(e.to_string()))?;
        let out = self.raw_call(&request, limits, cancel)?;
        let result = from_json_typed(&out, &op.output, "")
            .and_then(|v| check_value(&v, &op.output, "").map(|_| v))
            .map_err(|e| {
                AdapterError::Result(format!(
                    "result is outside the declared output type: {}",
                    at_message(&e)
                ))
            })?;
        Ok(to_json_typed(&result, &op.output))
    }

    /// Send request bytes and decode the result envelope (the `ok` value is not yet typed).
    pub(crate) fn raw_call(
        &self,
        request: &[u8],
        limits: &AdapterLimits,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<J, AdapterError> {
        if request.len() > limits.max_input_bytes {
            return Err(AdapterError::Limit(format!(
                "operand of {} bytes; the limit is {}",
                request.len(),
                limits.max_input_bytes
            )));
        }
        let out = host::run_export_cancellable(
            &self.module,
            &limits.call,
            "cl_adapter_call",
            Some(request),
            cancel,
        )?;
        if out.len() > limits.max_result_bytes {
            return Err(AdapterError::Result(format!(
                "result of {} bytes; the limit is {}",
                out.len(),
                limits.max_result_bytes
            )));
        }
        let env: Envelope = serde_json::from_slice(&out)
            .map_err(|e| AdapterError::Result(format!("malformed result envelope: {e}")))?;
        match (env.ok, env.error) {
            (Some(v), None) => Ok(v),
            (None, Some(r)) if is_error_code(&r.code) => Err(AdapterError::Refused {
                code: r.code,
                message: printable(&r.message),
            }),
            (None, Some(_)) => Err(AdapterError::Result(
                "error code must match [A-Z][A-Z0-9_]{0,63}".into(),
            )),
            _ => Err(AdapterError::Result(
                "result envelope must hold exactly one of `ok` and `error`".into(),
            )),
        }
    }
}

fn at_message(e: &RtError) -> String {
    if e.at.is_empty() {
        e.message.clone()
    } else {
        format!("{}: {}", e.at, e.message)
    }
}

fn is_error_code(c: &str) -> bool {
    c.len() <= 64
        && c.starts_with(|x: char| x.is_ascii_uppercase())
        && c.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Guest text as it may appear in a report: bounded, without control characters.
pub(crate) fn printable(m: &str) -> String {
    m.chars()
        .take(MAX_MESSAGE_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The adapters available to one evaluation, with its limits and cancellation flag. Adapters are
/// found by name and by the digest the mapping pins.
pub struct AdapterSet {
    adapters: Vec<Arc<Adapter>>,
    limits: AdapterLimits,
    cancel: Option<Arc<AtomicBool>>,
    left_ms: Cell<u64>,
}

impl AdapterSet {
    pub fn new(
        adapters: Vec<Arc<Adapter>>,
        limits: AdapterLimits,
        cancel: Option<Arc<AtomicBool>>,
    ) -> AdapterSet {
        let left_ms = Cell::new(limits.total_ms);
        AdapterSet {
            adapters,
            limits,
            cancel,
            left_ms,
        }
    }

    fn find(&self, c: &PluginCall<'_>) -> Result<&Adapter, AdapterError> {
        find(self.adapters.iter().map(|a| a.as_ref()), c)
    }
}

/// The installed adapter a mapping pins.
pub fn find<'a>(
    installed: impl Iterator<Item = &'a Adapter>,
    c: &PluginCall<'_>,
) -> Result<&'a Adapter, AdapterError> {
    let named: Vec<&Adapter> = installed.filter(|a| a.manifest.name == c.plugin).collect();
    match named.iter().find(|a| a.digest == c.digest) {
        Some(a) => Ok(a),
        None if named.is_empty() => Err(AdapterError::CapabilityDenied(format!(
            "no {RUNTIME_ADAPTER} plugin '{}' is installed and granted",
            c.plugin
        ))),
        None => Err(AdapterError::DigestMismatch(format!(
            "the mapping pins plugin '{}' at {}, installed is {}",
            c.plugin, c.digest, named[0].digest
        ))),
    }
}

/// Check every plugin operation of a mapping against the installed adapters. One message per
/// problem, with the JSON pointer of the node.
pub fn check_uses<'a>(
    installed: impl Iterator<Item = &'a Adapter> + Clone,
    uses: &[PluginUse<'_>],
) -> Vec<(String, AdapterError)> {
    let mut seen = BTreeSet::new();
    uses.iter()
        .filter_map(|u| {
            let e = find(installed.clone(), &u.call)
                .and_then(|a| a.check_use(u))
                .err()?;
            seen.insert((u.at.to_string(), e.to_string()))
                .then(|| (u.at.to_string(), e))
        })
        .collect()
}

impl PluginHost for AdapterSet {
    fn call(&self, c: PluginCall<'_>, input: &J) -> Result<J, RtError> {
        let typed = |e: AdapterError| RtError::new(e.code(), "", e.to_string());
        let a = self.find(&c).map_err(typed)?;
        let left = self.left_ms.get();
        if left == 0 {
            return Err(typed(AdapterError::Limit(format!(
                "the time budget of {} ms for all plugin calls is used up",
                self.limits.total_ms
            ))));
        }
        let mut limits = self.limits.clone();
        limits.call.timeout_ms = limits.call.timeout_ms.min(left);
        let t0 = Instant::now();
        let r = a.call(c.operation, input, &limits, self.cancel.as_ref());
        let used = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.left_ms.set(left.saturating_sub(used));
        r.map_err(typed)
    }
}
