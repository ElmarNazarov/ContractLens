//! The published JSON Schemas (2020-12) of the document formats, derived from the Rust types
//! that read and write them (SD-04, spec §10), so a schema cannot drift from the code.
//!
//! Only built with the `json-schema` feature: `cargo run -p contractlens-cli --example
//! gen-schemas` writes `schemas/`, the same command with `-- --check` compares.
use contractlens_core::dsl::{API_VERSION, LossPolicy, MappingSpec};
use contractlens_core::ir::TransformIr;
use contractlens_core::schema::SchemaIr;
use contractlens_verify::{ObligationResult, Report};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde_json::{Value, json};

/// Base of every `$id`; the rest is the path under `schemas/`.
pub const ID_BASE: &str = "https://contractlens.io/schemas/";

/// Which side of the format a schema describes.
#[derive(Clone, Copy)]
enum Side {
    /// Documents people write: defaults are optional.
    Input,
    /// Documents ContractLens writes: members that are always written are required.
    Output,
}

fn derive<T: JsonSchema>(side: Side, path: &str, title: &str, description: &str) -> Value {
    let settings = SchemaSettings::draft2020_12();
    let settings = match side {
        Side::Input => settings.for_deserialize(),
        Side::Output => settings.for_serialize(),
    };
    let mut v = settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value();
    v["$id"] = json!(format!("{ID_BASE}{path}"));
    v["title"] = json!(title);
    v["description"] = json!(description);
    v
}

/// Replace the schema of a root member that a Rust `String` cannot describe precisely.
fn refine(schema: &mut Value, member: &str, extra: Value) {
    let m = schema["properties"][member]
        .as_object_mut()
        .unwrap_or_else(|| panic!("schema has no member '{member}'"));
    m.extend(extra.as_object().expect("object").clone());
}

/// serde aliases are not part of the derived schema: the DSL reads `otherwise` for `else`
/// (exactly one of them).
fn accept_otherwise(schema: &mut Value) {
    let branches = schema["$defs"]["Expr"]["oneOf"]
        .as_array_mut()
        .expect("Expr is a tagged union");
    let cond = branches
        .iter_mut()
        .find(|b| b["properties"]["op"]["const"] == "if")
        .expect("the `if` expression");
    cond["properties"]["otherwise"] = cond["properties"]["else"].clone();
    cond["required"]
        .as_array_mut()
        .expect("required")
        .retain(|r| r != "else");
    cond["oneOf"] = json!([{"required": ["else"]}, {"required": ["otherwise"]}]);
}

fn digests(schema: &mut Value, members: &[&str]) {
    for m in members {
        refine(schema, m, json!({"pattern": "^sha256:[0-9a-f]{64}$"}));
    }
}

/// Every published schema: path under `schemas/` and document.
pub fn all() -> Vec<(&'static str, Value)> {
    let verdicts = json!({"enum": ["verified", "rejected", "inconclusive"]});

    let p_ir = "schema-ir/schema-ir.v1.json";
    let mut schema_ir = derive::<SchemaIr>(
        Side::Output,
        p_ir,
        "ContractLens schema IR v1",
        "Canonical form of an imported schema (CL-FR-07), as `schema inspect --json`, the REST API and bundles carry it. Constructs the importer cannot represent are kept in `unsupported` or as `opaque` types.",
    );
    refine(
        &mut schema_ir,
        "kind",
        json!({"const": contractlens_core::SCHEMA_IR_VERSION}),
    );

    let p_map = "mapping/mapping.v1.json";
    let mut mapping = derive::<MappingSpec>(
        Side::Input,
        p_map,
        "ContractLens mapping document v1",
        "The mapping DSL (CL-FR-11), in YAML or JSON. The schema covers the shape only: paths, types and operators are checked against the source and target schemas by `contractlens check`.",
    );
    refine(&mut mapping, "apiVersion", json!({"const": API_VERSION}));
    accept_otherwise(&mut mapping);

    let p_loss = "loss/loss-policy.v1.json";
    let loss = derive::<LossPolicy>(
        Side::Input,
        p_loss,
        "ContractLens loss policy v1",
        "The `lossPolicy` member of a mapping document (CL-FR-18): allowed and prohibited losses with their reviewer, rationale and severity.",
    );

    let p_tir = "transform-ir/transform-ir.v1.json";
    let mut transform = derive::<TransformIr>(
        Side::Output,
        p_tir,
        "ContractLens transform IR v1",
        "Canonical typed form of a compiled mapping (CL-FR-13). Its digest binds proofs, artifacts and bundles. Operator arity and scopes are checked by the loader in addition to this schema.",
    );
    refine(
        &mut transform,
        "kind",
        json!({"const": contractlens_core::IR_VERSION}),
    );
    digests(
        &mut transform,
        &["specDigest", "sourceSchemaDigest", "targetSchemaDigest"],
    );

    let p_ob = "obligation/obligation.v1.json";
    let obligation = derive::<ObligationResult>(
        Side::Output,
        p_ob,
        "ContractLens obligation result v1",
        "One proof obligation with its status (CL-FR-18..22). Empirical results are reported apart from the proof status; a witness was replayed by the reference interpreter when `validated` is true.",
    );

    let p_rep = "result/report.v1.json";
    let mut report = derive::<Report>(
        Side::Output,
        p_rep,
        "ContractLens verification report v1",
        "All obligations of one mapping or composition with the toolchain, profile and assumptions they are bound to: `report` in `verify --json`, and `report.json` of a stored result.",
    );
    refine(&mut report, "verdict", verdicts.clone());

    let p_meta = "result/result.v1.json";
    let mut meta = derive::<crate::store::ResultMeta>(
        Side::Output,
        p_meta,
        "ContractLens stored result v1",
        "Identity of a stored verification result and the digests it is bound to: `results --json`, and `meta.json` of a stored result.",
    );
    refine(&mut meta, "verdict", verdicts);
    refine(
        &mut meta,
        "kind",
        json!({"enum": ["verification", "composition"]}),
    );

    let p_fix = "fixtures/fixtures.v1.json";
    let mut fixtures = derive::<crate::FixtureFile>(
        Side::Input,
        p_fix,
        "ContractLens fixture file v1",
        "Examples a mapping is tested with (CL-FR-24): written by hand, or by `fixtures export` and `fixtures generate`.",
    );
    // Absent or null in files written before the tag existed.
    refine(
        &mut fixtures,
        "format",
        json!({"enum": [crate::FIXTURES_FORMAT, null]}),
    );

    vec![
        (p_fix, fixtures),
        (p_loss, loss),
        (p_map, mapping),
        (p_ob, obligation),
        (p_rep, report),
        (p_meta, meta),
        (p_ir, schema_ir),
        (p_tir, transform),
    ]
}

/// The committed text of a schema.
pub fn render(schema: &Value) -> String {
    let mut s = serde_json::to_string_pretty(schema).expect("json");
    s.push('\n');
    s
}

/// Schemas under `dir` (the repository's `schemas/`) that differ from the Rust types.
pub fn stale(dir: &std::path::Path) -> Vec<&'static str> {
    all()
        .into_iter()
        .filter(|(p, v)| std::fs::read_to_string(dir.join(p)).ok() != Some(render(v)))
        .map(|(p, _)| p)
        .collect()
}
