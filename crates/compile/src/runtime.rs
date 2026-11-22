//! WASM artifact creation: patch a transform IR into the audited runtime module.
use contractlens_core::ir::TransformIr;
use std::path::PathBuf;

pub const MAGIC: &[u8; 32] = b"CONTRACTLENS::IR-BLOB::v1\0\0\0\0\0\0\0";
pub const CAPACITY: usize = 256 * 1024;
pub const RUNTIME_FILE: &str = "contractlens_runtime.wasm";

/// Locate the runtime module: `CONTRACTLENS_RUNTIME_WASM`, next to the executable, under
/// `share/contractlens`, or in the cargo target directory of a development checkout.
pub fn locate() -> Result<PathBuf, String> {
    let mut cands = vec![];
    if let Ok(p) = std::env::var("CONTRACTLENS_RUNTIME_WASM") {
        cands.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(d) = exe.parent()
    {
        cands.push(d.join(RUNTIME_FILE));
        cands.push(d.join("../share/contractlens").join(RUNTIME_FILE));
    }
    let target = std::env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("target"));
    cands.push(target.join("wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm"));
    for c in &cands {
        if c.is_file() {
            return Ok(c.clone());
        }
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

pub fn load() -> Result<Vec<u8>, String> {
    let p = locate()?;
    std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
}

/// Produce a self-contained module for `ir`. The blob is located by its magic, which must
/// occur exactly once; its length prefix and contents are overwritten in place.
pub fn patch(runtime: &[u8], ir: &TransformIr) -> Result<Vec<u8>, String> {
    if runtime.get(..4) != Some(b"\0asm") {
        return Err("runtime is not a WebAssembly module".into());
    }
    let hits: Vec<usize> = runtime
        .windows(MAGIC.len())
        .enumerate()
        .filter(|(_, w)| *w == MAGIC)
        .map(|(i, _)| i)
        .collect();
    if hits.len() != 1 {
        return Err(format!(
            "runtime must contain exactly one IR blob marker, found {}",
            hits.len()
        ));
    }
    let json = ir.to_canonical_json().into_bytes();
    if json.len() > CAPACITY {
        return Err(format!(
            "transform IR is {} bytes, the runtime blob holds at most {CAPACITY}",
            json.len()
        ));
    }
    let start = hits[0] + MAGIC.len();
    if runtime.len() < start + 4 + CAPACITY {
        return Err("runtime blob is truncated".into());
    }
    let mut out = runtime.to_vec();
    out[start..start + 4].copy_from_slice(&(json.len() as u32).to_le_bytes());
    let data = start + 4;
    out[data..data + CAPACITY].fill(b' ');
    out[data..data + json.len()].copy_from_slice(&json);
    Ok(out)
}
