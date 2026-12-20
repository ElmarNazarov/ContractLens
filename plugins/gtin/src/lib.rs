//! Reference ContractLens runtime-adapter plugin: Global Trade Item Numbers.
//!
//! Adapter plugin ABI version 1 (import-free WebAssembly, linear memory exported as `memory`):
//! * `cl_alloc(len) -> ptr`
//! * `cl_adapter_info() -> u64`: `ptr << 32 | len` of `{"abiVersion", "name", "version",
//!   "operations"}`, which must equal `plugin.json`;
//! * `cl_adapter_call(ptr, len) -> u64`: input `{"abiVersion", "operation", "input"}`, output
//!   `{"ok": <value>}` or `{"error": {"code": ..., "message": ...}}`.
//!
//! Operations are pure: the host gives every call a new instance and may repeat it. The host
//! checks the operand and the result against the declared types.
use serde_json::{Value, json};

const MANIFEST: &str = include_str!("../plugin.json");

#[unsafe(no_mangle)]
pub extern "C" fn cl_alloc(len: u32) -> u32 {
    let mut v = Vec::<u8>::with_capacity(len as usize);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p as u32
}

/// The instance is dropped after the call, so results need no `free`.
fn out(v: &Value) -> u64 {
    let mut b = v.to_string().into_bytes().into_boxed_slice();
    let (p, n) = (b.as_mut_ptr() as u64, b.len() as u64);
    std::mem::forget(b);
    (p << 32) | n
}

#[unsafe(no_mangle)]
pub extern "C" fn cl_adapter_info() -> u64 {
    out(&info())
}

/// # Safety
/// `ptr`/`len` must describe a buffer written by the host after `cl_alloc`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cl_adapter_call(ptr: u32, len: u32) -> u64 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    out(&answer(bytes))
}

/// The contract compiled into the module, so that its digest covers it.
pub fn info() -> Value {
    let m: Value = serde_json::from_str(MANIFEST).unwrap_or_default();
    json!({"abiVersion": m["abiVersion"], "name": m["name"], "version": m["version"],
           "operations": m["operations"]})
}

pub fn answer(bytes: &[u8]) -> Value {
    match run(bytes) {
        Ok(v) => json!({"ok": v}),
        Err((code, message)) => json!({"error": {"code": code, "message": message}}),
    }
}

type Failure = (&'static str, String);

fn run(bytes: &[u8]) -> Result<Value, Failure> {
    let req: Value =
        serde_json::from_slice(bytes).map_err(|e| ("BAD_REQUEST", format!("not JSON: {e}")))?;
    let text = |k: &str| {
        req.get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| ("BAD_REQUEST", format!("`{k}` must be a string")))
    };
    match text("operation")? {
        "normalize" => normalize(text("input")?).map(Value::String),
        "is_valid" => Ok(json!(normalize(text("input")?).is_ok())),
        _ => Err(("BAD_REQUEST", "unknown operation".into())),
    }
}

fn normalize(s: &str) -> Result<String, Failure> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(("GTIN_DIGIT", "a GTIN has digits only".into()));
    }
    if ![8, 12, 13, 14].contains(&s.len()) {
        return Err((
            "GTIN_LENGTH",
            format!("a GTIN has 8, 12, 13 or 14 digits, got {}", s.len()),
        ));
    }
    let padded = format!("{s:0>14}");
    // Weights 3, 1, 3, ... over all 14 digits; the check digit itself has weight 1.
    let sum: u32 = padded
        .bytes()
        .enumerate()
        .map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 3 } else { 1 })
        .sum();
    if !sum.is_multiple_of(10) {
        return Err(("GTIN_CHECK", "the check digit does not match".into()));
    }
    Ok(padded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(op: &str, input: Value) -> Value {
        answer(
            json!({"abiVersion": 1, "operation": op, "input": input})
                .to_string()
                .as_bytes(),
        )
    }

    #[test]
    fn published_examples() {
        for (s, want) in [
            ("4006381333931", "04006381333931"),
            ("73513537", "00000073513537"),
            ("036000291452", "00036000291452"),
        ] {
            assert_eq!(call("normalize", json!(s)), json!({"ok": want}));
            assert_eq!(call("is_valid", json!(s)), json!({"ok": true}));
        }
    }

    #[test]
    fn refusals_are_typed() {
        for (s, code) in [
            (json!("4006381333932"), "GTIN_CHECK"),
            (json!("4006381x33931"), "GTIN_DIGIT"),
            (json!("123"), "GTIN_LENGTH"),
            (json!(7), "BAD_REQUEST"),
        ] {
            assert_eq!(call("normalize", s)["error"]["code"], code);
        }
        assert_eq!(call("other", json!(""))["error"]["code"], "BAD_REQUEST");
        assert_eq!(answer(b"\xff")["error"]["code"], "BAD_REQUEST");
        assert_eq!(info()["version"], env!("CARGO_PKG_VERSION"));
    }
}
