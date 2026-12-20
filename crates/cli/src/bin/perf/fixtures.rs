//! Deterministic inputs generated from a seed: a project with the 1000-node mapping of CL-NFR-07
//! and the 20-field mapping and 1 KiB records of CL-NFR-11.
use contractlens_verify::sample::Rng;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const SEED: u64 = 20_260_101;
pub const RECORD_BYTES: usize = 1024;
pub const RECORD_FIELDS: usize = 20;
/// Nested records of the 1000-node mapping and plain copies in each and at the top (see [`wide`]).
const GROUPS: usize = 27;
const GROUP_COPIES: usize = 29;
const TOP_COPIES: usize = 26;

pub struct Fixtures {
    pub project: PathBuf,
    /// 1000 expression nodes, `preserve_selected` (no inverse).
    pub wide: PathBuf,
    /// The same mapping in `bijective` mode: the check also synthesizes and checks the inverse.
    pub wide_bijective: PathBuf,
    /// The 20-field mapping.
    pub record: PathBuf,
}

/// Schema properties or output expressions by field name.
type Fields = Map<String, Value>;

fn string(max: u64) -> Value {
    json!({"type": "string", "maxLength": max})
}
fn decimal(precision: u32, scale: u32) -> Value {
    json!({"type": "number", "x-scale": scale, "x-precision": precision})
}
fn integer(min: i64, max: i64) -> Value {
    json!({"type": "integer", "minimum": min, "maximum": max})
}
fn enumeration(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}
fn field(path: &str) -> Value {
    json!({"op": "field", "path": path})
}

/// A closed object schema with every property required.
fn object(title: &str, props: Fields) -> Value {
    let required: Vec<&String> = props.keys().collect();
    json!({"title": title, "type": "object", "additionalProperties": false, "required": required, "properties": props})
}

/// Copies of fields with random types under the source path prefix `pre`.
fn copies(rng: &mut Rng, pre: &str, n: usize, [s, t, m]: [&mut Fields; 3]) {
    for i in 0..n {
        let ty = match rng.below(4) {
            0 => string(8 + rng.below(56)),
            1 => decimal(12 + rng.below(6) as u32, rng.below(5) as u32),
            2 => integer(0, 1_000 + rng.below(1_000_000) as i64),
            _ => json!({"type": "boolean"}),
        };
        s.insert(format!("f{i:02}"), ty.clone());
        t.insert(format!("t{i:02}"), ty);
        m.insert(format!("t{i:02}"), field(&format!("{pre}f{i:02}")));
    }
}

/// A decimal amount mapped to integer cents.
fn amount(name: &str, pre: &str, [s, t, m]: [&mut Fields; 3]) {
    let cents = format!("{name}_cents");
    s.insert(name.into(), decimal(12, 2));
    t.insert(cents.clone(), integer(-999_999_999_999, 999_999_999_999));
    let value = field(&format!("{pre}{name}"));
    m.insert(
        cents,
        json!({"op": "exact_minor_units", "value": value, "scale": 2}),
    );
}

/// Source schema, target schema and output expressions with exactly 1000 typed nodes each, the
/// default budget of CL-NFR-02: 27 nested records with 29 plain copies, an enum renaming and two
/// decimal-to-cents conversions each, plus 26 copies and one conversion at the top level.
/// (Schema nodes count the root record, every field and every enum value; expression nodes count
/// every operation.)
pub fn wide(seed: u64) -> (Value, Value, Fields) {
    let mut rng = Rng::new(seed);
    let (mut s, mut t, mut m) = (Map::new(), Map::new(), Map::new());
    for g in 0..GROUPS {
        let pre = format!("g{g:02}.");
        let (mut gs, mut gt, mut gm) = (Map::new(), Map::new(), Map::new());
        copies(&mut rng, &pre, GROUP_COPIES, [&mut gs, &mut gt, &mut gm]);
        for name in ["net", "tax"] {
            amount(name, &pre, [&mut gs, &mut gt, &mut gm]);
        }
        gs.insert("state".into(), enumeration(&["new", "paid", "void"]));
        gt.insert("status".into(), enumeration(&["open", "done", "gone"]));
        gm.insert(
            "status".into(),
            json!({"op": "map_enum", "value": field(&format!("{pre}state")),
                "cases": {"new": "open", "paid": "done", "void": "gone"}}),
        );
        s.insert(
            format!("g{g:02}"),
            object(&format!("SourceGroup{g:02}"), gs),
        );
        t.insert(
            format!("h{g:02}"),
            object(&format!("TargetGroup{g:02}"), gt),
        );
        m.insert(format!("h{g:02}"), json!({"op": "record", "fields": gm}));
    }
    copies(&mut rng, "", TOP_COPIES, [&mut s, &mut t, &mut m]);
    amount("total", "", [&mut s, &mut t, &mut m]);
    (object("WideSource", s), object("WideTarget", t), m)
}

const STATES: [&str; 4] = ["new", "paid", "shipped", "void"];
const CURRENCIES: [&str; 3] = ["EUR", "GBP", "USD"];
const TEXTS: [&str; 5] = ["customer", "city", "street", "sku", "channel"];
/// Decimal fields and their scales; those with scale 2 are mapped to integer cents.
const DECIMALS: [(&str, u32); 6] = [
    ("amount", 2),
    ("tax", 2),
    ("discount", 2),
    ("unit_price", 4),
    ("weight_kg", 3),
    ("fx_rate", 6),
];

/// Source schema, target schema and output expressions of the 20-field order mapping: renames,
/// an enum renaming, and exact decimal copies and conversions.
pub fn record_mapping() -> (Value, Value, Fields) {
    let (mut s, mut t, mut m) = (Map::new(), Map::new(), Map::new());
    let mut copy = |from: &str, to: &str, ty: Value| {
        s.insert(from.into(), ty.clone());
        t.insert(to.into(), ty);
        m.insert(to.into(), field(from));
    };
    for k in ["order_id", "invoice_id"] {
        copy(k, &format!("{k}_ref"), string(36));
    }
    for k in TEXTS {
        copy(k, &format!("{k}_name"), string(40));
    }
    for (k, scale) in DECIMALS.into_iter().filter(|(_, scale)| *scale != 2) {
        copy(k, &format!("{k}_value"), decimal(15, scale));
    }
    copy("currency", "currency_code", enumeration(&CURRENCIES));
    copy("quantity", "qty", integer(0, 1_000_000));
    copy("priority", "is_priority", json!({"type": "boolean"}));
    let timestamp = json!({"type": "string", "format": "date-time"});
    copy("created", "created_at", timestamp);
    copy("due", "due_on", json!({"type": "string", "format": "date"}));
    copy("memo", "note", string(1024));
    for (k, _) in DECIMALS.into_iter().filter(|(_, scale)| *scale == 2) {
        amount(k, "", [&mut s, &mut t, &mut m]);
    }
    s.insert("state".into(), enumeration(&STATES));
    t.insert(
        "status".into(),
        enumeration(&["open", "settled", "sent", "cancelled"]),
    );
    m.insert(
        "status".into(),
        json!({"op": "map_enum", "value": field("state"),
            "cases": {"new": "open", "paid": "settled", "shipped": "sent", "void": "cancelled"}}),
    );
    (object("Order", s), object("Invoice", t), m)
}

fn text(rng: &mut Rng, len: usize) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    (0..len)
        .map(|_| ALPHABET[rng.below(32) as usize] as char)
        .collect()
}

/// `n` distinct records of the 20-field mapping as JSON text, each exactly [`RECORD_BYTES`] bytes
/// (the memo field takes the padding). Decimals are JSON numbers; with `decimal_strings` they are
/// strings, the exact form the generated TypeScript package takes, which adds 12 quote bytes.
pub fn records(seed: u64, n: usize, decimal_strings: bool) -> Vec<String> {
    let mut rng = Rng::new(seed);
    (0..n)
        .map(|i| {
            let r = &mut rng;
            let mut o = Map::new();
            let mut put = |k: &str, v: Value| {
                o.insert(k.into(), v);
            };
            put("order_id", json!(format!("ORD-{i:08}-{}", text(r, 8))));
            put("invoice_id", json!(format!("INV-{i:08}-{}", text(r, 8))));
            for k in TEXTS {
                put(k, json!(text(r, 12)));
            }
            let decimals = DECIMALS.map(|(k, scale)| {
                let (int, frac) = (r.below(1_000_000), r.below(10u64.pow(scale)));
                (k, format!("{int}.{frac:0w$}", w = scale as usize))
            });
            for (k, v) in &decimals {
                put(k, Value::Number(v.parse().expect("decimal")));
            }
            put("state", json!(STATES[r.below(4) as usize]));
            put("currency", json!(CURRENCIES[r.below(3) as usize]));
            put("quantity", json!(r.below(1_000_000)));
            put("priority", json!(r.below(2) == 1));
            let (month, day) = (1 + r.below(12), 1 + r.below(28));
            let (h, min, sec) = (r.below(24), r.below(60), r.below(60));
            let created = format!("2026-{month:02}-{day:02}T{h:02}:{min:02}:{sec:02}Z");
            put("created", json!(created));
            put("due", json!(format!("2027-{month:02}-{day:02}")));
            put("memo", json!(""));
            let used = Value::Object(o.clone()).to_string().len();
            o.insert("memo".into(), json!(text(r, RECORD_BYTES - used)));
            if decimal_strings {
                for (k, v) in decimals {
                    o.insert(k.into(), json!(v));
                }
            }
            Value::Object(o).to_string()
        })
        .collect()
}

fn mapping(name: &str, schemas: [&str; 2], mode: &str, preserve: &[&str], m: &Fields) -> Value {
    let mut v = json!({"apiVersion": "contractlens.io/v1", "name": name, "source": schemas[0],
        "target": schemas[1], "mode": mode, "mapping": m});
    if !preserve.is_empty() {
        v["preserve"] = json!(preserve);
    }
    v
}

/// Write the project to `dir`. JSON files: the project, mapping and schema parsers read JSON as
/// the YAML subset it is.
pub fn write_project(dir: &Path, seed: u64) -> std::io::Result<Fixtures> {
    std::fs::create_dir_all(dir)?;
    let write = |name: &str, v: &Value| -> std::io::Result<PathBuf> {
        let p = dir.join(name);
        std::fs::write(&p, serde_json::to_vec_pretty(v)?)?;
        Ok(p)
    };
    let (ws, wt, wm) = wide(seed);
    let (os, ot, om) = record_mapping();
    for (name, schema) in [
        ("wide-source.json", &ws),
        ("wide-target.json", &wt),
        ("orders.json", &os),
        ("invoices.json", &ot),
    ] {
        write(name, schema)?;
    }
    let wide = ["wide-source", "wide-target"];
    let selected = mapping("wide", wide, "preserve_selected", &["f00", "total"], &wm);
    let bijective = mapping("wide-bijective", wide, "bijective", &[], &wm);
    let record = mapping(
        "order-invoice",
        ["orders", "invoices"],
        "preserve_selected",
        &["order_id", "state", "amount"],
        &om,
    );
    let project = json!({"apiVersion": "contractlens.io/v1", "kind": "Project", "name": "perf", "schemas": {
        "wide-source": {"file": "wide-source.json", "format": "jsonschema"},
        "wide-target": {"file": "wide-target.json", "format": "jsonschema"},
        "orders": {"file": "orders.json", "format": "jsonschema"},
        "invoices": {"file": "invoices.json", "format": "jsonschema"}}});
    Ok(Fixtures {
        project: write("contractlens.yaml", &project)?,
        wide: write("wide.json", &selected)?,
        wide_bijective: write("wide-bijective.json", &bijective)?,
        record: write("order-invoice.json", &record)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use contractlens_core::interp::forward_json;
    use contractlens_core::ir::TransformIr;
    use contractlens_engine::{Checked, check, project::Project};

    /// Write the fixtures to a fresh directory, check the chosen mapping, and clean up.
    fn checked(name: &str, pick: fn(&Fixtures) -> &PathBuf) -> Checked {
        let d = std::env::temp_dir().join(format!("cl-perf-{name}-{}", std::process::id()));
        let f = write_project(&d, SEED).unwrap();
        let c = check(&Project::open(&f.project).unwrap(), pick(&f)).unwrap();
        std::fs::remove_dir_all(d).unwrap();
        c
    }

    fn ir(c: &Checked) -> &TransformIr {
        c.ir()
            .unwrap_or_else(|e| panic!("{}: {:?}", e.message, e.diagnostics))
    }

    /// Typed schema nodes as the importer budgets them (root, fields, enum values).
    fn schema_nodes(v: &Value) -> usize {
        let fields = v["properties"].as_object();
        1 + v["enum"].as_array().map_or(0, Vec::len)
            + fields.map_or(0, |p| p.values().map(schema_nodes).sum())
    }

    #[test]
    fn the_wide_mapping_has_exactly_1000_nodes_and_type_checks() {
        let (s, t, _) = wide(SEED);
        assert_eq!((schema_nodes(&s), schema_nodes(&t)), (1000, 1000));
        let selected = checked("wide", |f| &f.wide);
        let bijective = checked("bijective", |f| &f.wide_bijective);
        for c in [&selected, &bijective] {
            let exprs: usize = c.spec.mapping.values().map(|e| e.count_nodes()).sum();
            assert_eq!(exprs, 1000);
        }
        assert!(ir(&selected).inverse.is_none());
        // Every source field, the 27 nested records included, has a synthesized inverse.
        let inverse = ir(&bijective).inverse.as_ref().expect("inverse");
        assert_eq!(inverse.len(), GROUPS + TOP_COPIES + 1);
    }

    #[test]
    fn records_are_1_kib_with_20_fields_and_map_exactly() {
        let c = checked("records", |f| &f.record);
        let ir = ir(&c);
        let strings = records(SEED, 50, true);
        for (r, s) in records(SEED, 50, false).iter().zip(&strings) {
            assert_eq!(r.len(), RECORD_BYTES);
            let v: Value = serde_json::from_str(r).unwrap();
            assert_eq!(v.as_object().unwrap().len(), RECORD_FIELDS);
            let out = forward_json(ir, &v).unwrap();
            assert_eq!(out.as_object().unwrap().len(), RECORD_FIELDS);
            let cents: u64 = v["amount"].to_string().replace('.', "").parse().unwrap();
            assert_eq!(out["amount_cents"].to_string(), cents.to_string());
            // The string form of the decimals is the same record.
            let v: Value = serde_json::from_str(s).unwrap();
            assert!(v["amount"].is_string());
            assert_eq!(forward_json(ir, &v).unwrap(), out);
        }
    }

    #[test]
    fn inputs_depend_only_on_the_seed() {
        assert_eq!(wide(1), wide(1));
        assert_ne!(wide(1), wide(2));
        assert_eq!(records(1, 5, false), records(1, 5, false));
        assert_ne!(records(1, 5, false), records(2, 5, false));
    }
}
