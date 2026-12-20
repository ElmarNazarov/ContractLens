//! Signed contract bundles (CL-FR-25): a deterministic ZIP with a manifest of SHA-256
//! digests and an Ed25519 signature over the canonical manifest. Verification is strict:
//! unsafe paths, unlisted or missing files, digest mismatches and untrusted or invalid
//! signatures all fail closed.
use crate::zipfile;
use contractlens_core::digest::sha256;
use contractlens_core::value::canonical_json;
use ed25519_dalek::{Signature, Signer};
pub use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value as J;

pub const MANIFEST: &str = "manifest.json";
pub const SIGNATURE: &str = "manifest.sig";
pub const BUNDLE_KIND: &str = "contractlens.bundle/v1";
/// JSON Schema of `manifest.json` (schemas/bundle/manifest.v1.json), checked before parsing.
pub const MANIFEST_SCHEMA_V1: &str = include_str!("../../../schemas/bundle/manifest.v1.json");

/// Validate `v` against the subset of JSON Schema used by [`MANIFEST_SCHEMA_V1`]: `type`
/// (string or list), `const`, `enum`, `required`, `properties`, `additionalProperties`
/// (boolean or schema), `items`, `minLength`, `minimum`. Unknown keywords are annotations.
pub fn validate_schema(schema: &J, v: &J, at: &str) -> Result<(), String> {
    let fail = |why: String| {
        Err(format!(
            "manifest {}: {why}",
            if at.is_empty() { "/" } else { at }
        ))
    };
    let Some(s) = schema.as_object() else {
        return Ok(());
    };
    if let Some(t) = s.get("type") {
        let types: Vec<&str> = match t {
            J::String(x) => vec![x.as_str()],
            J::Array(a) => a.iter().filter_map(J::as_str).collect(),
            _ => vec![],
        };
        let is = |ty: &str| match ty {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            "integer" => v.as_u64().is_some() || v.as_i64().is_some(),
            "number" => v.is_number(),
            _ => false,
        };
        if !types.iter().any(|t| is(t)) {
            return fail(format!("expected {}", types.join(" or ")));
        }
    }
    if let Some(c) = s.get("const")
        && c != v
    {
        return fail(format!("expected {c}"));
    }
    if let Some(J::Array(e)) = s.get("enum")
        && !e.contains(v)
    {
        return fail(format!("{v} is not one of {}", J::Array(e.clone())));
    }
    if let (Some(n), Some(x)) = (s.get("minLength").and_then(J::as_u64), v.as_str())
        && (x.chars().count() as u64) < n
    {
        return fail(format!("shorter than {n} characters"));
    }
    if let Some(m) = s.get("minimum").and_then(J::as_i64)
        && v.as_i64().is_some_and(|x| x < m)
    {
        return fail(format!("below {m}"));
    }
    if let Some(o) = v.as_object() {
        if let Some(J::Array(req)) = s.get("required") {
            for r in req.iter().filter_map(J::as_str) {
                if !o.contains_key(r) {
                    return fail(format!("missing required member '{r}'"));
                }
            }
        }
        let props = s.get("properties").and_then(J::as_object);
        for (k, x) in o {
            let sub = format!("{at}/{k}");
            match props.and_then(|p| p.get(k)) {
                Some(ps) => validate_schema(ps, x, &sub)?,
                None => match s.get("additionalProperties") {
                    Some(J::Bool(false)) => return fail(format!("unexpected member '{k}'")),
                    Some(ap @ J::Object(_)) => validate_schema(ap, x, &sub)?,
                    _ => {}
                },
            }
        }
    }
    if let (Some(items), Some(a)) = (s.get("items"), v.as_array()) {
        for (i, x) in a.iter().enumerate() {
            validate_schema(items, x, &format!("{at}/{i}"))?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signer_ {
    pub alg: String,
    pub public_key: String,
    pub key_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub kind: String,
    pub name: String,
    pub compiler: String,
    pub semantics: String,
    pub ir_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    /// Versions and digests the evidence is bound to (solver, runtime, schemas, ...).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub provenance: std::collections::BTreeMap<String, String>,
    /// Manifest v1 sections (see schemas/bundle/manifest.v1.json).
    pub versions: J,
    pub schemas: J,
    pub policy_refs: J,
    pub approvals: J,
    pub tests: J,
    pub backend_checks: J,
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    pub unverified: bool,
    pub files: Vec<FileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<Signer_>,
}

/// Manifest v1 sections supplied by the exporter.
#[derive(Clone, Debug, Default)]
pub struct Sections {
    /// `{product, compiler, semantics, ir, abi, runtime, solver}`.
    pub versions: J,
    /// `[{role, digest, license}]`.
    pub schemas: J,
    /// `[{name, digest}]` (digests only, never policy text).
    pub policy_refs: J,
    /// `[{id, digest}]`.
    pub approvals: J,
    /// `{witnessFixtures, userFixtures: {digest, count} | null, differential | null}`.
    pub tests: J,
    /// `[{target, status, detail}]`.
    pub backend_checks: J,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub unverified: bool,
}

impl Manifest {
    pub fn canonical(&self) -> Vec<u8> {
        canonical_json(&serde_json::to_value(self).expect("manifest")).into_bytes()
    }
}

/// Reject absolute, parent-relative, backslash, drive, device-like and control-character paths.
pub fn safe_path(p: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("unsafe path '{p}': {why}"));
    if p.is_empty() || p.len() > 255 {
        return bad("empty or too long");
    }
    if p.starts_with('/') || p.contains('\\') || p.contains(':') {
        return bad("absolute, drive or backslash path");
    }
    if p.chars().any(|c| c.is_control()) {
        return bad("control character");
    }
    for seg in p.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return bad("empty, '.' or '..' segment");
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return bad("segment ends with '.' or space");
        }
        let stem = seg.split('.').next().unwrap_or("").to_ascii_uppercase();
        if [
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2", "LPT3",
        ]
        .contains(&stem.as_str())
        {
            return bad("reserved device name");
        }
    }
    Ok(())
}

pub fn key_id(pk: &VerifyingKey) -> String {
    sha256(&pk.to_bytes())[7..23].to_string()
}

pub fn generate_key() -> Result<SigningKey, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("no OS randomness: {e}"))?;
    Ok(SigningKey::from_bytes(&b))
}

pub fn signing_key_from_hex(s: &str) -> Result<SigningKey, String> {
    let b = hex::decode(s.trim()).map_err(|_| "signing key is not hex")?;
    let b: [u8; 32] = b.try_into().map_err(|_| "signing key must be 32 bytes")?;
    Ok(SigningKey::from_bytes(&b))
}

pub fn verifying_key_from_hex(s: &str) -> Result<VerifyingKey, String> {
    let b = hex::decode(s.trim()).map_err(|_| "public key is not hex")?;
    let b: [u8; 32] = b.try_into().map_err(|_| "public key must be 32 bytes")?;
    VerifyingKey::from_bytes(&b).map_err(|e| format!("invalid public key: {e}"))
}

pub struct BundleInput<'a> {
    pub name: &'a str,
    pub ir_digest: &'a str,
    pub verdict: Option<&'a str>,
    pub provenance: std::collections::BTreeMap<String, String>,
    pub sections: Sections,
    pub files: Vec<(String, Vec<u8>)>,
}

pub fn export(input: BundleInput, key: Option<&SigningKey>) -> Result<Vec<u8>, String> {
    let mut files = input.files;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut seen = std::collections::BTreeSet::new();
    for (p, _) in &files {
        safe_path(p)?;
        if p == MANIFEST || p == SIGNATURE {
            return Err(format!("'{p}' is reserved"));
        }
        if !seen.insert(p.to_lowercase()) {
            return Err(format!("duplicate path '{p}' (case-insensitive)"));
        }
    }
    let manifest = Manifest {
        kind: BUNDLE_KIND.into(),
        name: input.name.into(),
        compiler: contractlens_core::COMPILER_VERSION.into(),
        semantics: contractlens_core::SEMANTICS_VERSION.into(),
        ir_digest: input.ir_digest.into(),
        verdict: input.verdict.map(String::from),
        provenance: input.provenance,
        versions: input.sections.versions,
        schemas: input.sections.schemas,
        policy_refs: input.sections.policy_refs,
        approvals: input.sections.approvals,
        tests: input.sections.tests,
        backend_checks: input.sections.backend_checks,
        stale: input.sections.stale,
        stale_reason: input.sections.stale_reason,
        unverified: input.sections.unverified,
        files: files
            .iter()
            .map(|(p, b)| FileEntry {
                path: p.clone(),
                sha256: sha256(b),
                size: b.len() as u64,
            })
            .collect(),
        signer: key.map(|k| {
            let pk = k.verifying_key();
            Signer_ {
                alg: "ed25519".into(),
                public_key: hex::encode(pk.to_bytes()),
                key_id: key_id(&pk),
            }
        }),
    };
    let mbytes = manifest.canonical();
    let schema: J = serde_json::from_str(MANIFEST_SCHEMA_V1).map_err(|e| e.to_string())?;
    validate_schema(
        &schema,
        &serde_json::from_slice(&mbytes).map_err(|e| e.to_string())?,
        "",
    )?;
    let mut entries = vec![(MANIFEST.to_string(), mbytes.clone())];
    if let Some(k) = key {
        let sig = k.sign(&mbytes);
        entries.push((
            SIGNATURE.to_string(),
            hex::encode(sig.to_bytes()).into_bytes(),
        ));
    }
    entries.extend(files);
    zipfile::write(&entries)
}

#[derive(Debug)]
pub struct Verified {
    pub manifest: Manifest,
    pub files: Vec<(String, Vec<u8>)>,
    /// Key id of the signer, only when it is one of the trusted keys.
    pub signed_by: Option<String>,
    /// Key id of a valid signature by a key that is not trusted (accepted only when no
    /// trusted signature is required): "signature valid, signer NOT trusted".
    pub untrusted_signer: Option<String>,
}

impl Verified {
    pub fn file(&self, p: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|(n, _)| n == p)
            .map(|(_, b)| b.as_slice())
    }
}

/// Verify a bundle: manifest schema (before anything else is parsed), canonical form,
/// signature, paths and digests. `require_signature` demands a valid signature by one of
/// `trusted`; otherwise a valid signature by another key is reported as `untrusted_signer`,
/// never as `signed_by`.
pub fn verify(
    zip: &[u8],
    trusted: &[VerifyingKey],
    require_signature: bool,
) -> Result<Verified, String> {
    let entries = zipfile::read(zip)?;
    let mut seen = std::collections::BTreeSet::new();
    for (p, _) in &entries {
        safe_path(p)?;
        if !seen.insert(p.to_lowercase()) {
            return Err(format!("duplicate entry '{p}'"));
        }
    }
    let get = |n: &str| entries.iter().find(|(p, _)| p == n).map(|(_, b)| b.clone());
    let mbytes = get(MANIFEST).ok_or("bundle has no manifest.json")?;
    let raw: J =
        serde_json::from_slice(&mbytes).map_err(|e| format!("manifest is not JSON: {e}"))?;
    let schema: J = serde_json::from_str(MANIFEST_SCHEMA_V1).map_err(|e| e.to_string())?;
    validate_schema(&schema, &raw, "")?;
    let manifest: Manifest =
        serde_json::from_slice(&mbytes).map_err(|e| format!("manifest is invalid: {e}"))?;
    if manifest.kind != BUNDLE_KIND {
        return Err(format!("unsupported bundle kind '{}'", manifest.kind));
    }
    if manifest.canonical() != mbytes {
        return Err("manifest is not in canonical form".into());
    }
    let mut signed_by = None;
    let mut untrusted_signer = None;
    match (get(SIGNATURE), &manifest.signer) {
        (Some(sig), Some(signer)) => {
            let pk = verifying_key_from_hex(&signer.public_key)?;
            let raw = hex::decode(String::from_utf8_lossy(&sig).trim())
                .map_err(|_| "signature is not hex")?;
            let raw: [u8; 64] = raw.try_into().map_err(|_| "signature must be 64 bytes")?;
            pk.verify_strict(&mbytes, &Signature::from_bytes(&raw))
                .map_err(|_| "signature does not match the manifest")?;
            if trusted.contains(&pk) {
                signed_by = Some(key_id(&pk));
            } else if require_signature {
                return Err(if trusted.is_empty() {
                    "no trusted keys configured to check the signature against".into()
                } else {
                    format!("bundle is signed by untrusted key {}", key_id(&pk))
                });
            } else {
                untrusted_signer = Some(key_id(&pk));
            }
        }
        (None, None) => {
            if require_signature {
                return Err("bundle is not signed".into());
            }
        }
        _ => return Err("signature and signer declaration do not match".into()),
    }
    let mut files = vec![];
    for f in &manifest.files {
        safe_path(&f.path)?;
        let b = get(&f.path)
            .ok_or_else(|| format!("file '{}' listed in the manifest is missing", f.path))?;
        if sha256(&b) != f.sha256 || b.len() as u64 != f.size {
            return Err(format!("digest mismatch for '{}' (tampered)", f.path));
        }
        files.push((f.path.clone(), b));
    }
    for (p, _) in &entries {
        if p != MANIFEST && p != SIGNATURE && !manifest.files.iter().any(|f| &f.path == p) {
            return Err(format!("file '{p}' is not listed in the manifest"));
        }
    }
    Ok(Verified {
        manifest,
        files,
        signed_by,
        untrusted_signer,
    })
}
