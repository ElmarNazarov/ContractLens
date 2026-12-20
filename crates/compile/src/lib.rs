//! Artifact backends and signed bundles.
pub mod abi;
pub mod adapter;
pub mod bundle;
pub mod corpus;
pub mod host;
pub mod plugin;
pub mod plugin_suite;
pub mod runtime;
pub mod wrappers;
pub mod zipfile;

use contractlens_core::ir::TransformIr;
use serde::{Deserialize, Serialize};

/// Proof status of the IR an artifact is generated from, as of compile time. It is embedded in
/// the generated wrappers (`PROOF_STATUS`, `VERIFIED_RESULT`) and never in the WASM module, so
/// the module digest depends only on runtime + IR (CL-NFR-04). The status goes stale when the
/// mapping, schemas or toolchain drift; the compile record (`contractlens-artifact.json`) and
/// the server's staleness check are authoritative after that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofStatus {
    /// Stored verification result whose verdict is `verified` for this exact IR digest.
    pub verified_result: Option<String>,
}

impl ProofStatus {
    pub fn verified(result_id: impl Into<String>) -> Self {
        ProofStatus {
            verified_result: Some(result_id.into()),
        }
    }
    pub fn unverified() -> Self {
        ProofStatus::default()
    }
    /// `"verified"` or `"unverified"`.
    pub fn label(&self) -> &'static str {
        if self.verified_result.is_some() {
            "verified"
        } else {
            "unverified"
        }
    }
}

/// Declared target endpoint for the generated pure request builder (§8.3 "adapter request
/// builder pure"): no IO happens in generated code, the caller sends the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Endpoint {
    /// HTTP method (default `POST`).
    #[serde(default = "post")]
    pub method: String,
    /// Path template; `{field}` is replaced by the percent-encoded value of a top-level string
    /// or integer field of the target payload.
    pub path: String,
    /// Extra static headers (no secrets: the caller adds credentials at send time).
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    /// Add `Idempotency-Key: <sha256 of the canonical body>` (default true).
    #[serde(default = "yes")]
    pub idempotency_key: bool,
}

fn post() -> String {
    "POST".into()
}
fn yes() -> bool {
    true
}

impl Endpoint {
    /// Refuse descriptors that could smuggle secrets or break the request line.
    pub fn validate(&self) -> Result<(), String> {
        let m = self.method.as_str();
        if !["POST", "PUT", "PATCH"].contains(&m) {
            return Err(format!("endpoint method '{m}' must be POST, PUT or PATCH"));
        }
        if !self.path.starts_with('/') || self.path.chars().any(|c| c.is_control() || c == ' ') {
            return Err(
                "endpoint path must start with '/' and contain no spaces or control characters"
                    .into(),
            );
        }
        for (k, v) in &self.headers {
            let lk = k.to_ascii_lowercase();
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err(format!("endpoint header name '{k}' is not a token"));
            }
            if ["authorization", "cookie", "proxy-authorization"].contains(&lk.as_str())
                || lk.contains("token")
                || lk.contains("secret")
                || lk.contains("api-key")
                || lk.contains("apikey")
            {
                return Err(format!(
                    "endpoint header '{k}' looks like a credential; credentials are added by the caller at send time, never generated"
                ));
            }
            if v.chars().any(|c| c.is_control()) {
                return Err(format!("endpoint header '{k}' has a control character"));
            }
        }
        Ok(())
    }
}

/// Options for [`artifacts_with`].
#[derive(Clone, Debug, Default)]
pub struct ArtifactOptions {
    pub proof: ProofStatus,
    pub endpoint: Option<Endpoint>,
    /// Synthetic inputs (legal samples, validated witness inputs) seeding the parity corpus the
    /// generated packages replay in their tests; never user-supplied fixture data.
    pub corpus_inputs: Vec<serde_json::Value>,
}

/// Cases recorded in each generated package's test corpus.
pub const PACKAGE_CORPUS_CASES: usize = 600;

/// All generated artifact files for a mapping: patched WASM module, Python package and
/// TypeScript package (each wrapper ships its own copy of the module).
pub fn artifacts(
    ir: &TransformIr,
    runtime_wasm: &[u8],
    name: &str,
    proof: &ProofStatus,
) -> Result<Vec<(String, Vec<u8>)>, runtime::PatchError> {
    artifacts_with(
        ir,
        runtime_wasm,
        name,
        &ArtifactOptions {
            proof: proof.clone(),
            ..Default::default()
        },
    )
}

pub fn artifacts_with(
    ir: &TransformIr,
    runtime_wasm: &[u8],
    name: &str,
    opts: &ArtifactOptions,
) -> Result<Vec<(String, Vec<u8>)>, runtime::PatchError> {
    let wasm = runtime::patch(runtime_wasm, ir)?;
    let module = wrappers_name(name);
    let mut inputs = opts.corpus_inputs.clone();
    if inputs.is_empty() {
        inputs.push(corpus::plausible(&ir.source));
    }
    let cases = corpus::backend_cases(ir, &inputs, PACKAGE_CORPUS_CASES);
    let meta = wrappers::Meta {
        module: &module,
        proof: &opts.proof,
        endpoint: opts.endpoint.as_ref(),
        corpus: &cases,
    };
    let mut files = vec![("wasm/mapping.wasm".to_string(), wasm.clone())];
    files.extend(wrappers::python_package(ir, &meta));
    files.push((format!("python/{module}/runtime.wasm"), wasm.clone()));
    files.extend(wrappers::ts_package(ir, &meta));
    files.push(("ts/runtime.wasm".into(), wasm));
    Ok(files)
}

pub fn wrappers_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("contractlens_{}", s.trim_matches('_'))
}

/// Deterministic package version of a generated wrapper: the compiler version with the IR digest
/// as local/build metadata (`0.1.0+ir.0123456789ab`), valid for PEP 440 and SemVer.
pub fn package_version(ir: &TransformIr) -> String {
    let d = ir.digest();
    let hex = d.strip_prefix("sha256:").unwrap_or(&d);
    format!(
        "{}+ir.{}",
        contractlens_core::COMPILER_VERSION,
        &hex[..12.min(hex.len())]
    )
}
