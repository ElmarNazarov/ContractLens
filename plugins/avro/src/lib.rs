//! Reference ContractLens schema-import plugin for Apache Avro (JSON schema form).
//!
//! Plugin ABI (import-free WebAssembly, linear memory exported as `memory`):
//! * `cl_alloc(len) -> ptr`, `cl_free(ptr, len)`
//! * `cl_import(ptr, len) -> u64`: input `{"name": ..., "text": ...}`, output `ptr << 32 | len`
//!   of `{"ok": <SchemaIR entities>}` or `{"error": {"message": ...}}`.
//!
//! The plugin returns only `entities` (canonical types), the `root` and informational
//! `diagnostics` (core diagnostic shape); the host computes digests, provenance and validates
//! every type. Constructs it cannot represent become `opaque`, never dropped.
//!
//! Avro data carries numbers, not text: temporal logical types (`date`, `time-*`,
//! `timestamp-*`, `local-timestamp-*`) are the integers Avro encodes, with a unit annotation
//! naming the encoding (`epoch-days`, `epoch-ms`, ...), never RFC 3339 dates or timestamps.
//! `decimal` on `bytes`/`fixed` is a two's-complement byte string, so it stays opaque. A logical
//! type that is unknown or does not fit its underlying type is ignored, as the Avro
//! specification requires: the underlying type is used and an info diagnostic says so.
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
    let names = entity_names(&cx.records)?;
    let mut ents = Map::new();
    for (full, mut ty) in std::mem::take(&mut cx.ents) {
        rename_refs(&mut ty, &names);
        ents.insert(names[&full].clone(), ty);
    }
    Ok(json!({"entities": ents, "root": names[&root], "diagnostics": cx.diags}))
}

/// The integer type and unit annotation of a temporal Avro logical type on its underlying type
/// (`int` or `long`); `None` when the pair is not a temporal logical type of the specification.
fn temporal(underlying: &str, logical: &str) -> Option<(Value, &'static str)> {
    let int32 = || json!({"kind": "int", "min": i32::MIN, "max": i32::MAX});
    let int64 = || json!({"kind": "int"});
    Some(match (underlying, logical) {
        ("int", "date") => (int32(), "epoch-days"),
        ("int", "time-millis") => (int32(), "ms-since-midnight"),
        ("long", "time-micros") => (int64(), "us-since-midnight"),
        ("long", "timestamp-millis") => (int64(), "epoch-ms"),
        ("long", "timestamp-micros") => (int64(), "epoch-us"),
        ("long", "timestamp-nanos") => (int64(), "epoch-ns"),
        ("long", "local-timestamp-millis") => (int64(), "local-epoch-ms"),
        ("long", "local-timestamp-micros") => (int64(), "local-epoch-us"),
        ("long", "local-timestamp-nanos") => (int64(), "local-epoch-ns"),
        _ => return None,
    })
}

/// Entity name of every record full name. Entity names must not contain '.', because
/// annotation keys (`Entity.path.to.field`) and mapping refs (`schema#Entity`) address entities
/// by a dot-free name: a record keeps its short name when no other record shares it, and
/// otherwise gets its full name with '.' replaced by '_' (`com.x.Order` -> `com_x_Order`).
fn entity_names(
    records: &std::collections::BTreeSet<String>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let short = |f: &str| f.rsplit('.').next().unwrap_or(f).to_string();
    let mut count = std::collections::BTreeMap::<String, usize>::new();
    for f in records {
        *count.entry(short(f)).or_default() += 1;
    }
    let mut names = std::collections::BTreeMap::new();
    let mut owner = std::collections::BTreeMap::<String, &str>::new();
    for f in records {
        let s = short(f);
        let n = if count[&s] == 1 {
            s
        } else {
            f.replace('.', "_")
        };
        if let Some(other) = owner.insert(n.clone(), f) {
            return Err(format!(
                "Avro names '{other}' and '{f}' both map to entity name '{n}'"
            ));
        }
        names.insert(f.clone(), n);
    }
    Ok(names)
}

fn rename_refs(v: &mut Value, names: &std::collections::BTreeMap<String, String>) {
    match v {
        Value::Object(o) => {
            if o.get("kind").and_then(Value::as_str) == Some("ref")
                && let Some(n) = o
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(|n| names.get(n))
            {
                o.insert("name".into(), Value::String(n.clone()));
            }
            for x in o.values_mut() {
                rename_refs(x, names);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| rename_refs(x, names)),
        _ => {}
    }
}

/// Largest decimal precision the canonical types (and the i64-bounded runtime) represent.
const MAX_DECIMAL_PRECISION: u64 = 18;

/// Named Avro types, keyed by full name (`namespace.name`, Avro 1.11 "Names"). Records become
/// entities (named by [`entity_names`]); enums and fixed types are inlined where referenced. A
/// full name may be defined only once, so two records with the same short name in different
/// namespaces stay distinct and a redefinition is an error instead of silently replacing the
/// first type.
#[derive(Default)]
struct Cx {
    ents: Map<String, Value>,
    records: std::collections::BTreeSet<String>,
    inline: Map<String, Value>,
    /// Unit annotation of the field type being converted (temporal logical types).
    unit: Option<&'static str>,
    /// Informational diagnostics (ignored logical types).
    diags: Vec<Value>,
    /// Pointer of the field being converted, for diagnostics.
    at: String,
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
            self.unit = None;
            self.at = format!("{name}/{fname}");
            let (ty, nullable) = self.field_type(&f["type"], &ns, depth)?;
            // Avro defaults apply on schema evolution, not to missing JSON fields: required.
            let mut field =
                json!({"name": fname, "type": ty, "required": true, "nullable": nullable});
            // The unit of a temporal logical type; on an array it applies to the items.
            if let Some(u) = self.unit.take() {
                field["annotations"] = json!({"unit": u});
            }
            fields.push(field);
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
                // Avro decimals are two's-complement byte strings (also in Avro's JSON
                // encoding), not decimal numbers: no canonical decimal describes that data.
                let d = if p == 0 || p > MAX_DECIMAL_PRECISION || s > p {
                    json!({"kind": "opaque", "reason": format!(
                        "decimal({p},{s}) is outside precision 1..={MAX_DECIMAL_PRECISION} with scale <= precision"
                    )})
                } else {
                    json!({"kind": "opaque", "reason": format!(
                        "Avro decimal({p},{s}) on {k} is a two's-complement byte string, not a decimal number"
                    )})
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
            (Some(u @ ("int" | "long")), Some(l)) if temporal(u, l).is_some() => {
                let (ty, unit) = temporal(u, l).ok_or("temporal type")?;
                self.unit = Some(unit);
                Ok(ty)
            }
            (Some("string"), Some("uuid")) => {
                Ok(json!({"kind": "identifier", "namespace": "uuid", "maxLen": 36}))
            }
            (Some("enum"), _) => {
                self.named_inline(t, ns, json!({"kind": "enum", "values": t["symbols"]}))
            }
            (Some("array"), _) => {
                let (item, nullable) = self.field_type(&t["items"], ns, depth + 1)?;
                if !nullable {
                    return Ok(json!({"kind": "vector", "item": item}));
                }
                // A list with items of an unreadable type would be refused at run time, and a
                // reference or a nested list may lead to one: such an array stays one opaque
                // field (retained, never proved).
                Ok(match item["kind"].as_str() {
                    Some("opaque" | "ref" | "vector") | None => {
                        json!({"kind": "opaque", "reason": "Avro array with nullable items"})
                    }
                    _ => json!({"kind": "vector", "item": {"kind": "nullable", "of": item}}),
                })
            }
            (Some("record"), _) => {
                Ok(json!({"kind": "ref", "name": self.record(t, ns, depth + 1)?}))
            }
            (Some("map"), _) => {
                Ok(json!({"kind": "opaque", "reason": "Avro maps have unbounded keys"}))
            }
            (Some(p), l) => {
                if let Some(l) = l {
                    // Unknown, or not defined on this underlying type: ignored (Avro spec).
                    self.diags.push(json!({
                        "code": "AVRO_LOGICAL_TYPE_IGNORED",
                        "severity": "info",
                        "path": format!("/{}", self.at),
                        "message": format!(
                            "logical type '{l}' is not modeled on '{p}'; the underlying type is used"
                        ),
                    }));
                }
                self.ty(&json!(p), ns, depth)
            }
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
    fn arrays_with_nullable_scalar_items_have_nullable_items() {
        let out = import(json!({"type": "record", "name": "Order", "fields": [
            {"name": "tags", "type": {"type": "array", "items": ["null", "string"]}},
            {"name": "ids", "type": {"type": "array", "items": "long"}},
            {"name": "raw", "type": {"type": "array", "items": ["null", "bytes"]}},
            {"name": "next", "type": {"type": "array", "items": ["null", "Order"]}},
            {"name": "rows", "type": {"type": "array", "items": ["null", {"type": "array", "items": "bytes"}]}}
        ]}))
        .unwrap();
        let f = &out["entities"]["Order"]["fields"];
        assert_eq!(
            f[0]["type"],
            json!({"kind": "vector", "item": {"kind": "nullable", "of": {"kind": "string"}}})
        );
        assert_eq!(
            f[1]["type"],
            json!({"kind": "vector", "item": {"kind": "int"}})
        );
        for i in 2..5 {
            assert_eq!(f[i]["type"]["kind"], "opaque", "{}", f[i]);
        }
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
        // Colliding short names get dot-free qualified names; a unique one keeps its short name.
        assert_eq!(e["a_Address"]["fields"][0]["name"], "zip");
        assert_eq!(e["b_Address"]["fields"][0]["name"], "amount");
        assert!(e.get("Address").is_none());
        let f = &e["Order"]["fields"];
        assert_eq!(f[0]["type"], json!({"kind": "ref", "name": "a_Address"}));
        assert_eq!(f[1]["type"], json!({"kind": "ref", "name": "b_Address"}));
        assert_eq!(f[2]["type"], json!({"kind": "ref", "name": "a_Address"}));
        assert_eq!(out["root"], "Order");
        assert!(e.as_object().unwrap().keys().all(|k| !k.contains('.')));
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
        // Entities are keyed by their (unique) short names, so annotations can address them.
        assert_eq!(out["root"], "Order");
        let f = &out["entities"]["Order"]["fields"];
        assert_eq!(f[0]["type"]["name"], "Address");
        assert_eq!(f[1]["type"]["name"], "Address");
        assert_eq!(f[3]["type"], json!({"kind": "enum", "values": ["A", "B"]}));
        let a = &out["entities"]["Address"]["fields"][0];
        assert_eq!(a["type"]["name"], "Address");
        assert_eq!(a["nullable"], true);
    }

    #[test]
    fn qualified_entity_names_that_collide_fail() {
        // `C` and `a_C` are both ambiguous short names, and the qualified name of `a.C` is
        // `a_C`, the same as the record `a_C` in the null namespace: refused, never merged.
        let e = import(json!({"type": "record", "name": "a_C", "fields": [
            {"name": "x", "type": {"type": "record", "name": "C", "namespace": "a", "fields": []}},
            {"name": "y", "type": {"type": "record", "name": "C", "namespace": "b", "fields": []}},
            {"name": "z", "type": {"type": "record", "name": "a_C", "namespace": "q", "fields": []}}
        ]}))
        .unwrap_err();
        assert!(e.contains("both map to entity name"), "{e}");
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
        // In range too: the data is a two's-complement byte string, never a decimal number.
        assert_eq!(dec(12, 2)["kind"], "opaque");
        assert!(
            dec(12, 2)["reason"]
                .as_str()
                .unwrap()
                .contains("two's-complement")
        );
        assert_eq!(dec(18, 18)["kind"], "opaque");
    }

    fn field(t: Value) -> (Value, Value) {
        let out =
            import(json!({"type": "record", "name": "R", "fields": [{"name": "f", "type": t}]}))
                .unwrap();
        (
            out["entities"]["R"]["fields"][0].clone(),
            out["diagnostics"].clone(),
        )
    }

    #[test]
    fn temporal_logical_types_are_integers_with_a_unit() {
        let (f, _) = field(json!({"type": "long", "logicalType": "timestamp-millis"}));
        assert_eq!(f["type"], json!({"kind": "int"}));
        assert_eq!(f["annotations"]["unit"], "epoch-ms");
        let (f, _) = field(json!({"type": "long", "logicalType": "timestamp-micros"}));
        assert_eq!(f["annotations"]["unit"], "epoch-us");
        let (f, _) = field(json!({"type": "int", "logicalType": "date"}));
        assert_eq!(
            f["type"],
            json!({"kind": "int", "min": i32::MIN, "max": i32::MAX})
        );
        assert_eq!(f["annotations"]["unit"], "epoch-days");
        let (f, _) = field(json!({"type": "int", "logicalType": "time-millis"}));
        assert_eq!(f["annotations"]["unit"], "ms-since-midnight");
        // Never the canonical timestamp/date kinds (RFC 3339 strings).
        for (u, l) in [("long", "timestamp-millis"), ("int", "date")] {
            let (f, _) = field(json!({"type": u, "logicalType": l}));
            assert_ne!(f["type"]["kind"], "timestamp");
            assert_ne!(f["type"]["kind"], "date");
        }
        // Nullable unions and arrays keep the unit on the field (it applies to the items).
        let (f, _) = field(json!(["null", {"type": "long", "logicalType": "timestamp-millis"}]));
        assert_eq!(f["nullable"], true);
        assert_eq!(f["annotations"]["unit"], "epoch-ms");
        let (f, _) =
            field(json!({"type": "array", "items": {"type": "int", "logicalType": "date"}}));
        assert_eq!(f["type"]["kind"], "vector");
        assert_eq!(f["annotations"]["unit"], "epoch-days");
        // A plain field after a nested record carries no unit of the nested fields.
        let out = import(json!({"type": "record", "name": "R", "fields": [
            {"name": "n", "type": {"type": "record", "name": "N", "fields": [
                {"name": "t", "type": {"type": "long", "logicalType": "timestamp-millis"}}]}},
            {"name": "x", "type": "long"}
        ]}))
        .unwrap();
        assert!(
            out["entities"]["R"]["fields"][0]
                .get("annotations")
                .is_none()
        );
        assert!(
            out["entities"]["R"]["fields"][1]
                .get("annotations")
                .is_none()
        );
        assert_eq!(
            out["entities"]["N"]["fields"][0]["annotations"]["unit"],
            "epoch-ms"
        );
    }

    #[test]
    fn unknown_logical_types_fall_back_with_an_info_diagnostic() {
        let (f, d) = field(json!({"type": "long", "logicalType": "x-epoch-weeks"}));
        assert_eq!(f["type"], json!({"kind": "int"}));
        assert!(f.get("annotations").is_none());
        assert_eq!(d[0]["code"], "AVRO_LOGICAL_TYPE_IGNORED");
        assert_eq!(d[0]["severity"], "info");
        assert_eq!(d[0]["path"], "/R/f");
        // A known logical type on the wrong underlying type is ignored the same way.
        let (f, d) = field(json!({"type": "long", "logicalType": "date"}));
        assert_eq!(f["type"], json!({"kind": "int"}));
        assert_eq!(d[0]["code"], "AVRO_LOGICAL_TYPE_IGNORED");
        // Known, modeled logical types add no diagnostic.
        let (_, d) = field(json!({"type": "int", "logicalType": "date"}));
        assert_eq!(d, json!([]));
    }
}
