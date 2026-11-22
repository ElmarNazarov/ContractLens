//! Reference ContractLens schema-import plugin for Apache Avro (JSON schema form).
//!
//! Plugin ABI (import-free WebAssembly, linear memory exported as `memory`):
//! * `cl_alloc(len) -> ptr`, `cl_free(ptr, len)`
//! * `cl_import(ptr, len) -> u64`: input `{"name": ..., "text": ...}`, output `ptr << 32 | len`
//!   of `{"ok": <SchemaIR entities>}` or `{"error": {"message": ...}}`.
//!
//! The plugin returns only `entities` (canonical types); the host computes digests, provenance
//! and validates every type. Constructs it cannot represent become `opaque`, never dropped.
use serde_json::{Map, Value, json};

#[unsafe(no_mangle)]
pub extern "C" fn cl_alloc(len: u32) -> u32 {
    let mut v = Vec::<u8>::with_capacity(len as usize);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p as u32
}

/// # Safety
/// `ptr`/`len` must come from `cl_alloc` or a result of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cl_free(ptr: u32, len: u32) {
    unsafe { drop(Vec::from_raw_parts(ptr as *mut u8, 0, len as usize)) }
}

fn out(v: Value) -> u64 {
    let mut b = serde_json::to_vec(&v)
        .unwrap_or_default()
        .into_boxed_slice();
    let (p, n) = (b.as_mut_ptr() as u64, b.len() as u64);
    std::mem::forget(b);
    (p << 32) | n
}

/// # Safety
/// `ptr`/`len` must describe a buffer written by the host after `cl_alloc`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cl_import(ptr: u32, len: u32) -> u64 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    out(match run(bytes) {
        Ok(v) => json!({"ok": v}),
        Err(m) => json!({"error": {"message": m}}),
    })
}

pub fn run(bytes: &[u8]) -> Result<Value, String> {
    let req: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let text = req["text"].as_str().ok_or("missing text")?;
    let schema: Value =
        serde_json::from_str(text).map_err(|e| format!("invalid Avro JSON: {e}"))?;
    let mut entities = Map::new();
    let root = record(&schema, &mut entities, 0)?;
    Ok(json!({"entities": entities, "root": root}))
}

fn record(s: &Value, ents: &mut Map<String, Value>, depth: u32) -> Result<String, String> {
    if depth > 16 {
        return Err("nesting too deep".into());
    }
    if s["type"] != "record" {
        return Err("top-level Avro schema must be a record".into());
    }
    let name = s["name"].as_str().ok_or("record without name")?.to_string();
    let mut fields = vec![];
    for f in s["fields"].as_array().ok_or("record without fields")? {
        let fname = f["name"].as_str().ok_or("field without name")?;
        let (ty, nullable) = field_type(&f["type"], ents, depth)?;
        let mut field = json!({"name": fname, "type": ty, "required": true, "nullable": nullable});
        if f.get("default").is_some() {
            // Avro defaults apply on schema evolution, not to missing JSON fields.
            field["required"] = json!(true);
        }
        fields.push(field);
    }
    ents.insert(
        name.clone(),
        json!({"kind": "record", "fields": fields, "closed": true}),
    );
    Ok(name)
}

fn field_type(
    t: &Value,
    ents: &mut Map<String, Value>,
    depth: u32,
) -> Result<(Value, bool), String> {
    if let Some(u) = t.as_array() {
        let non_null: Vec<&Value> = u.iter().filter(|x| *x != "null").collect();
        if non_null.len() == 1 && u.len() == 2 {
            return Ok((ty(non_null[0], ents, depth)?, true));
        }
        return Ok((
            json!({"kind": "opaque", "reason": "Avro union with more than one non-null branch"}),
            false,
        ));
    }
    Ok((ty(t, ents, depth)?, false))
}

fn ty(t: &Value, ents: &mut Map<String, Value>, depth: u32) -> Result<Value, String> {
    if let Some(p) = t.as_str() {
        return Ok(match p {
            "string" => json!({"kind": "string"}),
            "boolean" => json!({"kind": "bool"}),
            "int" => json!({"kind": "int", "min": i32::MIN, "max": i32::MAX}),
            "long" => json!({"kind": "int"}),
            "float" | "double" => {
                json!({"kind": "opaque", "reason": "binary floating point is not supported"})
            }
            "bytes" => json!({"kind": "opaque", "reason": "bytes without logical type"}),
            other => json!({"kind": "ref", "name": other}),
        });
    }
    match (t["type"].as_str(), t["logicalType"].as_str()) {
        (Some("bytes" | "fixed"), Some("decimal")) => {
            let p = t["precision"].as_u64().ok_or("decimal without precision")?;
            let s = t["scale"].as_u64().unwrap_or(0);
            Ok(json!({"kind": "decimal", "precision": p, "scale": s}))
        }
        (Some("int"), Some("date")) => Ok(json!({"kind": "date"})),
        (Some("long"), Some("timestamp-millis" | "timestamp-micros")) => {
            Ok(json!({"kind": "timestamp"}))
        }
        (Some("string"), Some("uuid")) => {
            Ok(json!({"kind": "identifier", "namespace": "uuid", "maxLen": 36}))
        }
        (Some("enum"), _) => Ok(json!({"kind": "enum", "values": t["symbols"]})),
        (Some("array"), _) => {
            let (item, _) = field_type(&t["items"], ents, depth + 1)?;
            Ok(json!({"kind": "vector", "item": item}))
        }
        (Some("record"), _) => Ok(json!({"kind": "ref", "name": record(t, ents, depth + 1)?})),
        (Some("map"), _) => {
            Ok(json!({"kind": "opaque", "reason": "Avro maps have unbounded keys"}))
        }
        (Some(p), _) => ty(&json!(p), ents, depth),
        _ => Err("unrecognised Avro type".into()),
    }
}
