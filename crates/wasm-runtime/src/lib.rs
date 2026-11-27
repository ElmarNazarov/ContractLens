//! WebAssembly runtime module (CL-FR-23). The same reference interpreter as the CLI, compiled
//! to `wasm32-unknown-unknown` without imports. The transform IR is not compiled in: the
//! compiler patches it into `IR_BLOB` (located by its magic) so one audited runtime binary
//! serves every mapping and the artifact digest binds runtime + IR.
//!
//! ABI (all strings UTF-8 JSON, results packed as `ptr << 32 | len`):
//! * `cl_alloc(len) -> ptr`, `cl_free(ptr, len)`
//! * `cl_forward(ptr, len)`  input JSON -> `{"ok": target}` | `{"error": {...}}`
//! * `cl_backward(ptr, len)` `{"target": ...}` -> same envelope (bijective inverse; a lens IR
//!   refuses it with `E_COMPLEMENT_UNBOUND`)
//! * `cl_lens_get(ptr, len)` `{"source", "version", "createdAt"}` -> `{"ok": {"view", "snapshot"}}`
//! * `cl_lens_put(ptr, len)` `{"view", "snapshot", "expectedVersion"?, "now"?}` -> `{"ok": source}`;
//!   the snapshot is checked against mapping revision, integrity hash, version, TTL and
//!   entity key (§8.4) before it is used
//! * `cl_info()` -> `{"irDigest", "semantics", "mode", "irBytes"}`
use contractlens_core::interp::{
    RtError, backward_json, forward_json, lens_get_json, lens_put_json,
};
use contractlens_core::ir::TransformIr;

pub const MAGIC: &[u8; 32] = b"CONTRACTLENS::IR-BLOB::v1\0\0\0\0\0\0\0";
pub const CAPACITY: usize = 256 * 1024;

#[repr(C)]
pub struct IrBlob {
    pub magic: [u8; 32],
    pub len: [u8; 4],
    pub data: [u8; CAPACITY],
}

/// Filled with non-zero bytes so the whole blob is materialized in the data segment.
#[used]
#[unsafe(no_mangle)]
pub static IR_BLOB: IrBlob = IrBlob {
    magic: *MAGIC,
    len: [0xff; 4],
    data: [b' '; CAPACITY],
};

/// Copy of the patched IR. Volatile reads keep the optimizer from constant-folding the
/// placeholder contents of the immutable static.
fn ir_bytes() -> Vec<u8> {
    let p = &raw const IR_BLOB;
    let len = unsafe { core::ptr::read_volatile(&raw const (*p).len) };
    let n = u32::from_le_bytes(len) as usize;
    if n > CAPACITY {
        return vec![];
    }
    let base = unsafe { (&raw const (*p).data) as *const u8 };
    (0..n)
        .map(|i| unsafe { core::ptr::read_volatile(base.add(i)) })
        .collect()
}

fn load_ir() -> Result<TransformIr, String> {
    let b = ir_bytes();
    if b.is_empty() {
        return Err("runtime module has no transform IR patched in".into());
    }
    serde_json::from_slice(&b).map_err(|e| format!("embedded IR is invalid: {e}"))
}

fn pack(s: String) -> u64 {
    let b = s.into_bytes().into_boxed_slice();
    let len = b.len() as u64;
    let ptr = Box::into_raw(b) as *mut u8 as usize as u64;
    (ptr << 32) | len
}

fn err_env(code: &str, msg: &str) -> String {
    serde_json::json!({"error": {"code": code, "at": "", "message": msg}}).to_string()
}

fn rt_env(e: RtError) -> String {
    serde_json::json!({"error": {"code": e.code, "at": e.at, "message": e.message}}).to_string()
}

fn input(ptr: *const u8, len: usize) -> Result<serde_json::Value, String> {
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_alloc(len: usize) -> *mut u8 {
    let mut v = vec![0u8; len].into_boxed_slice();
    let p = v.as_mut_ptr();
    core::mem::forget(v);
    p
}

/// # Safety
/// `ptr`/`len` must come from `cl_alloc` or a packed result of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cl_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(unsafe { Box::from_raw(core::ptr::slice_from_raw_parts_mut(ptr, len)) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_forward(ptr: *const u8, len: usize) -> u64 {
    let out = (|| {
        let ir = load_ir().map_err(|e| err_env("E_RUNTIME", &e))?;
        let x = input(ptr, len).map_err(|e| err_env("E_INPUT", &e))?;
        forward_json(&ir, &x)
            .map(|y| serde_json::json!({"ok": y}).to_string())
            .map_err(rt_env)
    })();
    pack(out.unwrap_or_else(|e| e))
}

fn run(
    ptr: *const u8,
    len: usize,
    f: impl FnOnce(&TransformIr, &serde_json::Value) -> Result<serde_json::Value, RtError>,
) -> u64 {
    let out = (|| {
        let ir = load_ir().map_err(|e| err_env("E_RUNTIME", &e))?;
        let x = input(ptr, len).map_err(|e| err_env("E_INPUT", &e))?;
        f(&ir, &x)
            .map(|y| serde_json::json!({"ok": y}).to_string())
            .map_err(rt_env)
    })();
    pack(out.unwrap_or_else(|e| e))
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_backward(ptr: *const u8, len: usize) -> u64 {
    run(ptr, len, |ir, x| {
        let t = x.get("target").cloned().unwrap_or(serde_json::Value::Null);
        let c = x.get("complement").filter(|c| !c.is_null());
        backward_json(ir, &t, c)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_lens_get(ptr: *const u8, len: usize) -> u64 {
    run(ptr, len, lens_get_json)
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_lens_put(ptr: *const u8, len: usize) -> u64 {
    run(ptr, len, lens_put_json)
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_info() -> u64 {
    let out = match load_ir() {
        Ok(ir) => serde_json::json!({
            "irDigest": ir.digest(),
            "semantics": ir.semantics,
            "mode": ir.mode,
            "hasInverse": ir.inverse.is_some(),
            "irBytes": ir_bytes().len(),
        })
        .to_string(),
        Err(e) => err_env("E_RUNTIME", &e),
    };
    pack(out)
}
