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
    let mut cx = Cx::default();
    let root = cx.record(&schema, "", 0)?;
    Ok(json!({"entities": cx.ents, "root": root}))
}

/// Largest decimal precision the canonical types (and the i64-bounded runtime) represent.
const MAX_DECIMAL_PRECISION: u64 = 18;

/// Named Avro types, keyed by full name (`namespace.name`, Avro 1.11 "Names"). Records become
/// entities; enums and fixed types are inlined where referenced. A full name may be defined
/// only once, so two records with the same short name in different namespaces stay distinct
/// and a redefinition is an error instead of silently replacing the first type.
#[derive(Default)]
struct Cx {
    ents: Map<String, Value>,
    records: std::collections::BTreeSet<String>,
    inline: Map<String, Value>,
}

/// `(fullname, namespace)` of a named type declared inside namespace `ns`.
fn full_name(t: &Value, ns: &str) -> Result<(String, String), String> {
    let name = t["name"].as_str().ok_or("named Avro type without name")?;
    if name.is_empty() || name.starts_with('.') || name.ends_with('.') {
        return Err(format!("invalid Avro name '{name}'"));
    }
    if let Some(i) = name.rfind('.') {
        return Ok((name.to_string(), name[..i].to_string()));
    }
    let ns = match t.get("namespace") {
        Some(Value::String(n)) => n.clone(),
        Some(Value::Null) | None => ns.to_string(),
        Some(_) => return Err("Avro namespace must be a string".into()),
    };
    let full = if ns.is_empty() {
        name.to_string()
    } else {
        format!("{ns}.{name}")
    };
    Ok((full, ns))
}

impl Cx {
    fn define(&self, full: &str) -> Result<(), String> {
        if self.records.contains(full) || self.inline.contains_key(full) {
            return Err(format!("Avro name '{full}' is defined more than once"));
        }
        Ok(())
    }

    fn record(&mut self, s: &Value, ns: &str, depth: u32) -> Result<String, String> {
        if depth > 16 {
            return Err("nesting too deep".into());
        }
        if s["type"] != "record" {
            return Err("top-level Avro schema must be a record".into());
        }
        let (name, ns) = full_name(s, ns)?;
        self.define(&name)?;
        // Registered before the fields so that a self-reference resolves.
        self.records.insert(name.clone());
        let mut fields = vec![];
        for f in s["fields"].as_array().ok_or("record without fields")? {
            let fname = f["name"].as_str().ok_or("field without name")?;
            let (ty, nullable) = self.field_type(&f["type"], &ns, depth)?;
            // Avro defaults apply on schema evolution, not to missing JSON fields: required.
            fields.push(json!({"name": fname, "type": ty, "required": true, "nullable": nullable}));
        }
        self.ents.insert(
            name.clone(),
            json!({"kind": "record", "fields": fields, "closed": true}),
        );
        Ok(name)
    }

    fn field_type(&mut self, t: &Value, ns: &str, depth: u32) -> Result<(Value, bool), String> {
        if let Some(u) = t.as_array() {
            let non_null: Vec<&Value> = u.iter().filter(|x| *x != "null").collect();
            if non_null.len() == 1 && u.len() == 2 {
                return Ok((self.ty(non_null[0], ns, depth)?, true));
            }
            return Ok((
                json!({"kind": "opaque", "reason": "Avro union with more than one non-null branch"}),
                false,
            ));
        }
        Ok((self.ty(t, ns, depth)?, false))
    }

    /// Resolve a reference to a previously defined named type: a dotted name is a full name,
    /// otherwise the enclosing namespace applies (falling back to the null namespace).
    fn reference(&self, n: &str, ns: &str) -> Result<Value, String> {
        let mut cands = vec![];
        if !n.contains('.') && !ns.is_empty() {
            cands.push(format!("{ns}.{n}"));
        }
        cands.push(n.to_string());
        for c in &cands {
            if self.records.contains(c) {
                return Ok(json!({"kind": "ref", "name": c}));
            }
            if let Some(t) = self.inline.get(c) {
                return Ok(t.clone());
            }
        }
        Err(format!("unknown Avro type '{n}'"))
    }

    fn named_inline(&mut self, t: &Value, ns: &str, ty: Value) -> Result<Value, String> {
        let (full, _) = full_name(t, ns)?;
        self.define(&full)?;
        self.inline.insert(full, ty.clone());
        Ok(ty)
    }

    fn ty(&mut self, t: &Value, ns: &str, depth: u32) -> Result<Value, String> {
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
                "null" => json!({"kind": "opaque", "reason": "Avro null outside a union"}),
                other => self.reference(other, ns)?,
            });
        }
        match (t["type"].as_str(), t["logicalType"].as_str()) {
            (Some(k @ ("bytes" | "fixed")), Some("decimal")) => {
                let p = t["precision"].as_u64().ok_or("decimal without precision")?;
                let s = t["scale"].as_u64().unwrap_or(0);
                let d = if p == 0 || p > MAX_DECIMAL_PRECISION || s > p {
                    json!({"kind": "opaque", "reason": format!(
                        "decimal({p},{s}) is outside precision 1..={MAX_DECIMAL_PRECISION} with scale <= precision"
                    )})
                } else {
                    json!({"kind": "decimal", "precision": p, "scale": s})
                };
                if k == "fixed" {
                    self.named_inline(t, ns, d)
                } else {
                    Ok(d)
                }
            }
            (Some("fixed"), _) => self.named_inline(
                t,
                ns,
                json!({"kind": "opaque", "reason": "fixed without a supported logical type"}),
            ),
            (Some("int"), Some("date")) => Ok(json!({"kind": "date"})),
            (Some("long"), Some("timestamp-millis" | "timestamp-micros")) => {
                Ok(json!({"kind": "timestamp"}))
            }
            (Some("string"), Some("uuid")) => {
                Ok(json!({"kind": "identifier", "namespace": "uuid", "maxLen": 36}))
            }
            (Some("enum"), _) => {
                self.named_inline(t, ns, json!({"kind": "enum", "values": t["symbols"]}))
            }
            (Some("array"), _) => {
                let (item, _) = self.field_type(&t["items"], ns, depth + 1)?;
                Ok(json!({"kind": "vector", "item": item}))
            }
            (Some("record"), _) => {
                Ok(json!({"kind": "ref", "name": self.record(t, ns, depth + 1)?}))
            }
            (Some("map"), _) => {
                Ok(json!({"kind": "opaque", "reason": "Avro maps have unbounded keys"}))
            }
            (Some(p), _) => self.ty(&json!(p), ns, depth),
            _ => Err("unrecognised Avro type".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(schema: Value) -> Result<Value, String> {
        run(
            serde_json::to_vec(&json!({"name": "s", "text": schema.to_string()}))
                .unwrap()
                .as_slice(),
        )
    }

    #[test]
    fn same_short_name_in_two_namespaces_stays_distinct() {
        let out = import(json!({"type": "record", "name": "Order", "fields": [
            {"name": "ship", "type": {"type": "record", "name": "Address", "namespace": "a",
                "fields": [{"name": "zip", "type": "string"}]}},
            {"name": "bill", "type": {"type": "record", "name": "Address", "namespace": "b",
                "fields": [{"name": "amount", "type": "long"}]}},
            {"name": "ship2", "type": "a.Address"}
        ]}))
        .unwrap();
        let e = &out["entities"];
        assert_eq!(e["a.Address"]["fields"][0]["name"], "zip");
        assert_eq!(e["b.Address"]["fields"][0]["name"], "amount");
        assert!(e.get("Address").is_none());
        let f = &e["Order"]["fields"];
        assert_eq!(f[0]["type"], json!({"kind": "ref", "name": "a.Address"}));
        assert_eq!(f[1]["type"], json!({"kind": "ref", "name": "b.Address"}));
        assert_eq!(f[2]["type"], json!({"kind": "ref", "name": "a.Address"}));
        assert_eq!(out["root"], "Order");
    }

    #[test]
    fn namespaces_are_inherited_and_references_resolve() {
        let out = import(
            json!({"type": "record", "name": "Order", "namespace": "com.x", "fields": [
                {"name": "a", "type": {"type": "record", "name": "Address",
                    "fields": [{"name": "next", "type": ["null", "Address"]}]}},
                {"name": "b", "type": "Address"},
                {"name": "s", "type": {"type": "enum", "name": "St", "symbols": ["A", "B"]}},
                {"name": "t", "type": "com.x.St"}
            ]}),
        )
        .unwrap();
        assert_eq!(out["root"], "com.x.Order");
        let f = &out["entities"]["com.x.Order"]["fields"];
        assert_eq!(f[0]["type"]["name"], "com.x.Address");
        assert_eq!(f[1]["type"]["name"], "com.x.Address");
        assert_eq!(f[3]["type"], json!({"kind": "enum", "values": ["A", "B"]}));
        let a = &out["entities"]["com.x.Address"]["fields"][0];
        assert_eq!(a["type"]["name"], "com.x.Address");
        assert_eq!(a["nullable"], true);
    }

    #[test]
    fn redefinitions_and_unknown_names_fail() {
        let e = import(json!({"type": "record", "name": "Order", "fields": [
            {"name": "x", "type": {"type": "record", "name": "A", "fields": []}},
            {"name": "y", "type": {"type": "record", "name": "A", "fields": [
                {"name": "z", "type": "long"}]}}
        ]}))
        .unwrap_err();
        assert!(e.contains("defined more than once"), "{e}");
        let e = import(json!({"type": "record", "name": "Order", "fields": [
            {"name": "x", "type": "Missing"}]}))
        .unwrap_err();
        assert!(e.contains("unknown Avro type"), "{e}");
    }

    #[test]
    fn decimals_beyond_the_canonical_range_are_opaque() {
        let dec = |p: u64, s: u64| {
            let out = import(
                json!({"type": "record", "name": "R", "fields": [{"name": "d",
                "type": {"type": "bytes", "logicalType": "decimal", "precision": p, "scale": s}}]}),
            )
            .unwrap();
            out["entities"]["R"]["fields"][0]["type"].clone()
        };
        assert_eq!(dec(60, 70)["kind"], "opaque");
        assert_eq!(dec(38, 2)["kind"], "opaque");
        assert_eq!(dec(5, 6)["kind"], "opaque");
        assert_eq!(
            dec(12, 2),
            json!({"kind": "decimal", "precision": 12, "scale": 2})
        );
        assert_eq!(dec(18, 18)["kind"], "decimal");
    }
}
