//! WASM artifact creation: patch a transform IR into the audited runtime module.
use contractlens_core::ir::TransformIr;
use std::path::PathBuf;

pub const MAGIC: &[u8; 32] = b"CONTRACTLENS::IR-BLOB::v1\0\0\0\0\0\0\0";
pub const CAPACITY: usize = 256 * 1024;
pub const RUNTIME_FILE: &str = "contractlens_runtime.wasm";
/// Linear-memory ceiling written into every artifact (64 KiB pages): 64 MiB, the same bound
/// as the host sandbox default, so every embedding (wasmi, wasmtime, JS engines) enforces it.
pub const MAX_MEMORY_PAGES: u32 = 1024;

/// Candidate locations, in order: `CONTRACTLENS_RUNTIME_WASM`, next to the executable, under
/// `share/contractlens`, and the cargo target directory of the checkout this binary was built
/// from (`CARGO_TARGET_DIR` at run or build time, else `<workspace>/target`). There is no
/// current-directory fallback: a module planted in an untrusted working tree is never picked up,
/// so a relative `CARGO_TARGET_DIR` at run time is ignored. `CONTRACTLENS_RUNTIME_WASM=off`
/// disables the WASM backend (interpreter-only environments): no candidate is returned.
pub fn candidates() -> Vec<PathBuf> {
    const WASM: &str = "wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm";
    let mut cands = vec![];
    if let Ok(p) = std::env::var("CONTRACTLENS_RUNTIME_WASM") {
        if p == "off" {
            return cands;
        }
        cands.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(d) = exe.parent()
    {
        cands.push(d.join(RUNTIME_FILE));
        cands.push(d.join("../share/contractlens").join(RUNTIME_FILE));
    }
    if let Ok(t) = std::env::var("CARGO_TARGET_DIR")
        && PathBuf::from(&t).is_absolute()
    {
        cands.push(PathBuf::from(t).join(WASM));
    }
    let built = option_env!("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")));
    cands.push(built.join(WASM));
    cands
}

/// Locate the runtime module (see [`candidates`]).
pub fn locate() -> Result<PathBuf, String> {
    let cands = candidates();
    for c in &cands {
        if c.is_file() {
            return Ok(c.clone());
        }
    }
    if cands.is_empty() {
        return Err("WASM backend disabled (CONTRACTLENS_RUNTIME_WASM=off)".into());
    }
    Err(format!(
        "WASM runtime module not found (looked in: {}); build it with `cargo build -p contractlens-wasm-runtime --profile wasm --target wasm32-unknown-unknown` or set CONTRACTLENS_RUNTIME_WASM",
        cands
            .iter()
            .map(|c| c.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Pin baked into this binary at build time (`CONTRACTLENS_RUNTIME_SHA256` set while compiling
/// this crate; the release images and CI release job do this, see deploy/docker/server.Dockerfile).
pub const BAKED_PIN: Option<&str> = option_env!("CONTRACTLENS_RUNTIME_SHA256");

/// Whether this build refuses an unpinned runtime (cargo feature `require-runtime-pin`, enabled
/// for release images). Development builds only warn.
pub const PIN_REQUIRED: bool = cfg!(feature = "require-runtime-pin");

fn nonempty(p: Option<&str>) -> Option<&str> {
    p.map(str::trim).filter(|p| !p.is_empty())
}

/// The pin in force, from the baked pin and the `CONTRACTLENS_RUNTIME_SHA256` run-time value.
/// A baked pin always wins: a run-time value can only repeat it (a different one is refused, so
/// the environment cannot redirect a release binary to another module). Without a baked pin the
/// run-time value is used. `required` makes "no pin at all" an error (fail closed).
pub fn pin_policy(
    baked: Option<&str>,
    runtime: Option<&str>,
    required: bool,
) -> Result<Option<String>, String> {
    let norm = |d: &str| d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase();
    match (nonempty(baked), nonempty(runtime)) {
        (Some(b), Some(r)) if norm(b) != norm(r) => Err(format!(
            "CONTRACTLENS_RUNTIME_SHA256={r} conflicts with the runtime digest {b} pinned in this build"
        )),
        (Some(b), _) => Ok(Some(b.to_string())),
        (None, Some(r)) => Ok(Some(r.to_string())),
        (None, None) if required => Err(
            "no WASM runtime digest is pinned and this build requires one (feature require-runtime-pin): rebuild with CONTRACTLENS_RUNTIME_SHA256 set to the audited runtime digest, or set it at run time".into(),
        ),
        (None, None) => Ok(None),
    }
}

/// Expected runtime digest (see [`pin_policy`]): `None` means unpinned (development builds warn
/// once on stderr, see [`unpinned_warning`]).
pub fn pinned_digest() -> Option<String> {
    pin_policy(
        BAKED_PIN,
        std::env::var("CONTRACTLENS_RUNTIME_SHA256").ok().as_deref(),
        false,
    )
    .ok()
    .flatten()
}

/// Human-readable pin status for `doctor`: (ok, detail).
pub fn pin_status(runtime: &[u8]) -> (bool, String) {
    let got = contractlens_core::digest::sha256(runtime);
    match pin_policy(
        BAKED_PIN,
        std::env::var("CONTRACTLENS_RUNTIME_SHA256").ok().as_deref(),
        PIN_REQUIRED,
    ) {
        Err(e) => (false, e),
        Ok(None) => (
            true,
            format!("{got} (NOT pinned: set CONTRACTLENS_RUNTIME_SHA256 to enforce it)"),
        ),
        Ok(Some(pin)) => match check_digest(runtime, &pin) {
            Ok(()) => (
                true,
                format!(
                    "{got} (pinned{})",
                    if nonempty(BAKED_PIN).is_some() {
                        " in this build"
                    } else {
                        " at run time"
                    }
                ),
            ),
            Err(e) => (false, e),
        },
    }
}

/// Refuse a runtime whose SHA-256 differs from `pin` (bare hex or `sha256:<hex>`).
pub fn check_digest(runtime: &[u8], pin: &str) -> Result<(), String> {
    let norm = |d: &str| {
        let d = d.trim();
        d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase()
    };
    let got = contractlens_core::digest::sha256(runtime);
    if norm(&got) != norm(pin) {
        return Err(format!(
            "WASM runtime digest {got} does not match the pinned runtime digest {pin} (CONTRACTLENS_RUNTIME_SHA256)"
        ));
    }
    Ok(())
}

/// The warning [`load`] reports when no runtime digest is pinned, naming the module that was
/// accepted on its location alone and its digest; `None` when a pin is in force.
pub fn unpinned_warning(path: &std::path::Path, runtime: &[u8]) -> Option<String> {
    if pinned_digest().is_some() {
        return None;
    }
    Some(format!(
        "warning: WASM runtime {} ({}) is not pinned; set CONTRACTLENS_RUNTIME_SHA256 to the audited runtime digest to enforce it",
        path.display(),
        contractlens_core::digest::sha256(runtime)
    ))
}

pub fn load() -> Result<Vec<u8>, String> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let pin = pin_policy(
        BAKED_PIN,
        std::env::var("CONTRACTLENS_RUNTIME_SHA256").ok().as_deref(),
        PIN_REQUIRED,
    )?;
    let p = locate()?;
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    if let Some(pin) = pin {
        check_digest(&bytes, &pin).map_err(|e| format!("{}: {e}", p.display()))?;
    } else if let Some(w) = unpinned_warning(&p, &bytes) {
        WARNED.call_once(|| eprintln!("{w}"));
    }
    Ok(bytes)
}

/// Why a runtime could not be patched with an IR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchError {
    /// The canonical IR does not fit the runtime's IR blob: a typed resource limit of the
    /// artifact format (RESOURCE_LIMIT, exit 4), not an infrastructure failure.
    TooLarge { bytes: usize, capacity: usize },
    /// The runtime file is not a WebAssembly module.
    NotWasm,
    /// The runtime module does not have the expected shape (memory section, blob marker).
    Malformed(String),
    /// The mapping calls a plugin operation. Artifacts are import-free and self-contained, so
    /// they cannot reach another module.
    PluginOperation(String),
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchError::TooLarge { bytes, capacity } => write!(
                f,
                "transform IR is {bytes} bytes; the WASM artifact format holds at most {capacity} (split the mapping or reduce the embedded schemas)"
            ),
            PatchError::NotWasm => write!(f, "runtime is not a WebAssembly module"),
            PatchError::Malformed(m) => write!(f, "runtime module is malformed: {m}"),
            PatchError::PluginOperation(op) => write!(
                f,
                "the mapping calls the plugin operation '{op}'; generated artifacts are import-free and cannot call a plugin"
            ),
        }
    }
}

impl std::error::Error for PatchError {}

impl From<PatchError> for String {
    fn from(e: PatchError) -> String {
        e.to_string()
    }
}

/// Produce a self-contained module for `ir`. The blob is located by its magic, which must
/// occur exactly once; its length prefix and contents are overwritten in place.
fn read_leb(b: &[u8], mut i: usize) -> Result<(u32, usize), String> {
    let (mut v, mut shift) = (0u64, 0);
    loop {
        let x = *b.get(i).ok_or("truncated module")?;
        i += 1;
        v |= u64::from(x & 0x7f) << shift;
        if x & 0x80 == 0 {
            return u32::try_from(v).map(|v| (v, i)).map_err(|e| e.to_string());
        }
        shift += 7;
        if shift > 28 {
            return Err("malformed LEB128 in module".into());
        }
    }
}

fn leb(mut v: u32, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// Rewrite the module's single 32-bit memory to declare `max_pages` as its maximum, so the
/// engine running the artifact (any host, including the generated wrappers) refuses to grow
/// it further. Other memory forms (imported, shared, 64-bit, several) are refused.
pub fn cap_memory(module: &[u8], max_pages: u32) -> Result<Vec<u8>, String> {
    let mut i = 8;
    while i < module.len() {
        let id = module[i];
        let (size, body) = read_leb(module, i + 1)?;
        let end = body
            .checked_add(size as usize)
            .filter(|e| *e <= module.len())
            .ok_or("truncated module section")?;
        if id == 5 {
            let s = &module[body..end];
            let (count, j) = read_leb(s, 0)?;
            let flag = *s.get(j).ok_or("truncated memory section")?;
            if count != 1 || flag > 1 {
                return Err("runtime must define exactly one unshared 32-bit memory".into());
            }
            let (min, k) = read_leb(s, j + 1)?;
            let (max, k) = if flag == 1 {
                let (m, k) = read_leb(s, k)?;
                (m.min(max_pages), k)
            } else {
                (max_pages, k)
            };
            if k != s.len() || min > max {
                return Err(format!(
                    "runtime memory section is malformed or needs more than {max_pages} pages"
                ));
            }
            let mut sec = vec![];
            leb(1, &mut sec);
            sec.push(1);
            leb(min, &mut sec);
            leb(max, &mut sec);
            let mut out = module[..i].to_vec();
            out.push(5);
            leb(sec.len() as u32, &mut out);
            out.extend_from_slice(&sec);
            out.extend_from_slice(&module[end..]);
            return Ok(out);
        }
        i = end;
    }
    Err("runtime defines no memory".into())
}

/// Bytes of `ir` as patched into the blob (canonical JSON), checked against [`CAPACITY`].
pub fn ir_blob(ir: &TransformIr) -> Result<Vec<u8>, PatchError> {
    let json = ir.to_canonical_json().into_bytes();
    if json.len() > CAPACITY {
        return Err(PatchError::TooLarge {
            bytes: json.len(),
            capacity: CAPACITY,
        });
    }
    Ok(json)
}

pub fn patch(runtime: &[u8], ir: &TransformIr) -> Result<Vec<u8>, PatchError> {
    if runtime.get(..4) != Some(b"\0asm") {
        return Err(PatchError::NotWasm);
    }
    if let Some(u) = contractlens_core::plugin_op::uses(ir).first() {
        return Err(PatchError::PluginOperation(format!(
            "{}.{}",
            u.call.plugin, u.call.operation
        )));
    }
    let json = ir_blob(ir)?;
    // Rewritten first: it shifts byte offsets, and the blob is located afterwards.
    let runtime = &cap_memory(runtime, MAX_MEMORY_PAGES).map_err(PatchError::Malformed)?;
    let hits: Vec<usize> = runtime
        .windows(MAGIC.len())
        .enumerate()
        .filter(|(_, w)| *w == MAGIC)
        .map(|(i, _)| i)
        .collect();
    if hits.len() != 1 {
        return Err(PatchError::Malformed(format!(
            "runtime must contain exactly one IR blob marker, found {}",
            hits.len()
        )));
    }
    let start = hits[0] + MAGIC.len();
    if runtime.len() < start + 4 + CAPACITY {
        return Err(PatchError::Malformed("runtime blob is truncated".into()));
    }
    let mut out = runtime.to_vec();
    out[start..start + 4].copy_from_slice(&(json.len() as u32).to_le_bytes());
    let data = start + 4;
    out[data..data + CAPACITY].fill(b' ');
    out[data..data + json.len()].copy_from_slice(&json);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_working_directory_fallback() {
        let cands = candidates();
        assert!(cands.last().is_some_and(|c| c.is_absolute()));
        assert!(!cands.iter().any(|c| c.starts_with("target")));
    }

    #[test]
    fn memory_maximum_is_declared() {
        // type-less module with one memory {min 2}, then a custom section that must survive.
        let m = [
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 5, 3, 1, 0, 2, 0, 3, 1, b'x', 9,
        ];
        let c = cap_memory(&m, 1024).unwrap();
        assert_eq!(&c[8..], &[5, 5, 1, 1, 2, 0x80, 0x08, 0, 3, 1, b'x', 9][..]);
        // An existing smaller maximum is kept; a minimum above the cap is refused.
        let m = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 5, 4, 1, 1, 2, 7];
        assert_eq!(&cap_memory(&m, 1024).unwrap()[8..], &[5, 4, 1, 1, 2, 7][..]);
        assert!(cap_memory(&m, 1).is_err());
        assert!(cap_memory(&m[..8], 1024).is_err());
    }

    #[test]
    fn digest_pin_is_enforced() {
        let wasm = b"\0asm\x01\0\0\0";
        let d = contractlens_core::digest::sha256(wasm);
        check_digest(wasm, &d).unwrap();
        check_digest(wasm, d.trim_start_matches("sha256:")).unwrap();
        let e = check_digest(wasm, &"0".repeat(64)).unwrap_err();
        assert!(e.contains("does not match"), "{e}");
    }

    #[test]
    fn pin_policy_fails_closed_when_required() {
        let d = "sha256:".to_string() + &"a".repeat(64);
        // Development: no pin is allowed (warned about elsewhere).
        assert_eq!(pin_policy(None, None, false), Ok(None));
        assert_eq!(pin_policy(None, Some(" "), false), Ok(None));
        // Release (require-runtime-pin): no pin at all is refused.
        let e = pin_policy(None, None, true).unwrap_err();
        assert!(e.contains("requires"), "{e}");
        // A baked pin wins and cannot be redirected by the environment.
        assert_eq!(pin_policy(Some(&d), None, true), Ok(Some(d.clone())));
        assert_eq!(
            pin_policy(
                Some(&d),
                Some(&d.to_uppercase().replace("SHA256:", "")),
                true
            ),
            Ok(Some(d.clone()))
        );
        let e = pin_policy(Some(&d), Some(&"b".repeat(64)), false).unwrap_err();
        assert!(e.contains("conflicts"), "{e}");
        // Without a baked pin the run-time value applies.
        assert_eq!(pin_policy(None, Some(&d), true), Ok(Some(d.clone())));
    }

    #[test]
    fn unpinned_runtime_is_reported() {
        let wasm = b"\0asm\x01\0\0\0";
        let w = unpinned_warning(std::path::Path::new("/x/rt.wasm"), wasm);
        if pinned_digest().is_some() {
            assert!(w.is_none());
        } else {
            let w = w.expect("an unpinned runtime is reported");
            assert!(w.contains("not pinned") && w.contains("/x/rt.wasm"), "{w}");
            assert!(w.contains(&contractlens_core::digest::sha256(wasm)), "{w}");
        }
    }
}
