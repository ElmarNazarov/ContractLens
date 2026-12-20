//! The published JSON Schemas in schemas/ (SD-04, spec §10): they match the Rust types, accept
//! every document the repository and the CLI produce, and reject what the parsers reject.
mod common;

use common::*;
use contractlens_core::dsl::MappingSpec;
use contractlens_core::limits::Limits;
use contractlens_engine::{FixtureFile, project::Project, schemas};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const MAPPING: &str = "mapping/mapping.v1.json";
const LOSS: &str = "loss/loss-policy.v1.json";
const FIXTURES: &str = "fixtures/fixtures.v1.json";
const SCHEMA_IR: &str = "schema-ir/schema-ir.v1.json";
const TRANSFORM: &str = "transform-ir/transform-ir.v1.json";
const OBLIGATION: &str = "obligation/obligation.v1.json";
const REPORT: &str = "result/report.v1.json";
const RESULT: &str = "result/result.v1.json";

/// A compiled JSON Schema. Compiling also checks the schema against the 2020-12 meta-schema.
struct Validator {
    schemas: boon::Schemas,
    root: boon::SchemaIndex,
}

impl Validator {
    fn new(schema: Value) -> Result<Validator, String> {
        let (mut schemas, mut c) = (boon::Schemas::new(), boon::Compiler::new());
        let at = "https://contractlens.test/schema.json";
        c.add_resource(at, schema).map_err(|e| e.to_string())?;
        let root = c.compile(at, &mut schemas).map_err(|e| format!("{e:#}"))?;
        Ok(Validator { schemas, root })
    }
    fn check(&self, v: &Value) -> Result<(), String> {
        self.schemas
            .validate(v, self.root)
            .map_err(|e| format!("{e:#}"))
    }
    fn is_valid(&self, v: &Value) -> bool {
        self.schemas.validate(v, self.root).is_ok()
    }
}

/// The validator of a committed schema (what users download, not the generated value).
fn schema(path: &str) -> Validator {
    let text = std::fs::read_to_string(repo().join("schemas").join(path)).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["$id"], json!(format!("{}{path}", schemas::ID_BASE)));
    assert_eq!(v["$schema"], "https://json-schema.org/draft/2020-12/schema");
    Validator::new(v).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[track_caller]
fn accept(s: &Validator, v: &Value, what: &str) {
    if let Err(e) = s.check(v) {
        panic!("{what}: {e}");
    }
}

fn parse(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap();
    contractlens_core::srcmap::parse(&text, &Limits::for_mappings())
        .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()))
        .value
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name()
                .is_none_or(|n| n != ".contractlens" && n != "node_modules")
            {
                files(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

/// Every YAML document under examples/ and bench/cases.
fn documents() -> Vec<(PathBuf, Value)> {
    let mut paths = vec![];
    files(&repo().join("examples"), &mut paths);
    files(&repo().join("bench/cases"), &mut paths);
    paths.sort();
    paths
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
        .map(|p| {
            let v = parse(&p);
            (p, v)
        })
        .collect()
}

fn mappings() -> Vec<(PathBuf, Value)> {
    documents()
        .into_iter()
        .filter(|(_, v)| v.get("mapping").is_some() && v.get("mode").is_some())
        .collect()
}

#[test]
fn committed_schemas_match_the_rust_types() {
    let stale = schemas::stale(&repo().join("schemas"));
    assert!(
        stale.is_empty(),
        "out of date: {stale:?}; run `just contracts` and review the diff"
    );
}

/// Every example and benchmark case: the mapping and its loss policy, the IR of both schemas
/// and the compiled transform IR.
#[test]
fn examples_and_benchmark_cases_validate() {
    let (map, loss, sir, tir) = (
        schema(MAPPING),
        schema(LOSS),
        schema(SCHEMA_IR),
        schema(TRANSFORM),
    );
    let all = mappings();
    assert!(all.len() > 100, "only {} mappings found", all.len());
    let mut compiled = 0;
    for (p, v) in &all {
        let what = p.display().to_string();
        accept(&map, v, &what);
        if let Some(l) = v.get("lossPolicy") {
            accept(&loss, l, &what);
        }
        let project = Project::discover(p.parent().unwrap()).unwrap();
        let c = contractlens_engine::check(&project, p).unwrap();
        // The canonical form is a valid document as well.
        accept(&map, &serde_json::to_value(&c.spec).unwrap(), &what);
        for ir in [&c.source, &c.target] {
            accept(&sir, &serde_json::to_value(ir).unwrap(), &what);
        }
        if let Some(ir) = &c.ir {
            compiled += 1;
            accept(&tir, &serde_json::to_value(ir).unwrap(), &what);
        }
    }
    assert!(compiled > 100, "only {compiled} mappings compile");
    let fix = schema(FIXTURES);
    let fixtures: Vec<_> = documents()
        .into_iter()
        .filter(|(_, v)| v.get("fixtures").is_some_and(Value::is_array))
        .collect();
    assert!(fixtures.len() >= 5, "{}", fixtures.len());
    for (p, v) in &fixtures {
        accept(&fix, v, &p.display().to_string());
    }
}

/// What the CLI writes: `--json` output, the result store and generated fixture files.
#[test]
fn cli_output_validates() {
    let (sir, tir, ob, rep, res) = (
        schema(SCHEMA_IR),
        schema(TRANSFORM),
        schema(OBLIGATION),
        schema(REPORT),
        schema(RESULT),
    );
    for (name, mapping, source) in [
        (
            "status-collision",
            "mappings/order-to-invoice.yaml",
            "schemas/erp-openapi.yaml",
        ),
        ("lens-complement", "mappings/order-view.yaml", ""),
        ("null-missing", "mappings/keep.yaml", ""),
        ("decimal-units", "mappings/charge.yaml", ""),
    ] {
        let d = example(name, "schemas");
        if !source.is_empty() {
            let (code, v) = cl_json(&d, &["schema", "inspect", "--file", source], &[]);
            assert_eq!(code, 0, "{v}");
            accept(&sir, &v, source);
        }
        let args = ["verify", mapping, "--samples", "50", "--allow-no-solver"];
        let (_, v) = cl_json(&d, &args, &[]);
        accept(&rep, &v["report"], name);
        for o in v["report"]["results"].as_array().unwrap() {
            accept(&ob, o, name);
        }
        let (code, list) = cl_json(&d, &["results"], &[]);
        assert_eq!((code, list.as_array().unwrap().len()), (0, 1));
        accept(&res, &list[0], name);
        let store = d
            .join(".contractlens/results")
            .join(v["resultId"].as_str().unwrap());
        for (file, s) in [
            ("meta.json", &res),
            ("report.json", &rep),
            ("ir-0.json", &tir),
            ("source-0.json", &sir),
            ("target-0.json", &sir),
        ] {
            accept(s, &parse(&store.join(file)), file);
        }
    }
}

#[test]
fn generated_fixture_files_validate() {
    let d = example("status-collision", "schemas-fixtures");
    let m = "mappings/order-to-invoice.yaml";
    let (code, out) = cl(
        &d,
        &[
            "fixtures",
            "generate",
            m,
            "--out",
            "gen.yaml",
            "--allow-unverified",
        ],
    );
    assert_eq!(code, 0, "{out}");
    accept(&schema(FIXTURES), &parse(&d.join("gen.yaml")), "gen.yaml");
}

#[test]
fn invalid_documents_are_rejected() {
    let map = json!({"apiVersion": "contractlens.io/v1", "source": "a#A", "target": "b#B",
        "mode": "preserve_selected", "mapping": {"x": {"op": "field", "path": "y"}}});
    let report = json!({"kind": "k", "semantics": "s", "compiler": "c", "irDigests": [], "mode": "lens",
        "profile": {"maxVectorItems": 1, "timeoutMs": 1, "memoryMb": 1, "maxObligations": 1, "totalBudgetMs": 1},
        "assumptions": [], "results": [], "verdict": "verified",
        "summary": {"proved": 0, "counterexample": 0, "unknown": 0, "notApplicable": 0, "invalidDomain": 0, "testedPass": 0, "testedFail": 0}});
    let result = json!({"id": "totality", "kind": "totality", "status": "PROVED", "elapsedMs": 1});
    let ir = json!({"kind": "contractlens.schema-ir/v1", "name": "a", "format": "jsonschema", "formatVersion": "",
        "sourceDigest": "sha256:0", "entities": {"A": {"kind": "int", "min": 0}}, "unsupported": [], "diagnostics": []});
    let digest = format!("sha256:{}", "0".repeat(64));
    let transform = json!({"kind": "contractlens.transform-ir/v1", "semantics": "s", "mode": "lens",
        "specDigest": digest, "sourceSchemaDigest": digest, "targetSchemaDigest": digest,
        "source": {"kind": "record", "fields": []}, "target": {"kind": "record", "fields": []},
        "outputs": [{"name": "x", "node": {"op": "item", "depth": 0, "ty": {"kind": "bool"}, "at": "/mapping/x"}}],
        "preserve": [], "assumptions": []});
    let cases: &[(&str, &Value, &[(&str, Value)])] = &[
        (
            MAPPING,
            &map,
            &[
                ("/apiVersion", json!("contractlens.io/v2")),
                ("/mode", json!("lossless")),
                ("/mapping/x/op", json!("shell")),
                ("/mapping/x/path", json!(3)),
                ("/mapping/x/eval", json!("1")),
                ("/lossPolicy", json!({"allow": "all"})),
                ("/lossPolicy", json!({"severity": {"a": "fatal"}})),
                ("/approved", json!(true)),
                ("/source", Value::Null),
                ("/domain", json!({"x": {"minimum": 1}})),
                (
                    "/mapping/x",
                    json!({"op": "if", "cond": {"op": "item"}, "then": {"op": "item"}}),
                ),
            ],
        ),
        (
            REPORT,
            &report,
            &[
                ("/verdict", json!("safe")),
                ("/results", json!([{"id": "x"}])),
                ("/summary/proved", json!(-1)),
                ("/profile", Value::Null),
            ],
        ),
        (
            OBLIGATION,
            &result,
            &[
                ("/status", json!("TESTED_PASS")), // empirical evidence is not a proof status
                ("/witness", json!({"inputs": []})),
                (
                    "/empirical",
                    json!({"status": "PROVED", "samples": 1, "seed": 1}),
                ),
                ("/elapsedMs", json!("fast")),
            ],
        ),
        (
            SCHEMA_IR,
            &ir,
            &[
                ("/kind", json!("contractlens.schema-ir/v2")),
                ("/entities/A/kind", json!("float")),
                ("/entities/A/min", json!("zero")),
                ("/unsupported", json!([{"path": "/x"}])),
                (
                    "/diagnostics",
                    json!([{"code": "X", "severity": "fatal", "message": "", "path": ""}]),
                ),
            ],
        ),
        (
            TRANSFORM,
            &transform,
            &[
                ("/kind", json!("contractlens.transform-ir/v0")),
                ("/specDigest", json!("md5:0")),
                ("/outputs/0/node/op", json!("eval")),
                ("/outputs/0/node/ty", Value::Null),
            ],
        ),
        (
            FIXTURES,
            &json!({"fixtures": [{"name": "a", "input": {}}]}),
            &[
                ("/fixtures/0/kind", json!("fuzz")),
                ("/fixtures/0/expected", json!({})),
                ("/fixtures/0/name", Value::Null),
                ("/format", json!("contractlens.io/v2 Fixtures")),
                ("/fixtures", json!({})),
            ],
        ),
    ];
    for (path, good, bad) in cases {
        let s = schema(path);
        accept(&s, good, path);
        for (at, value) in *bad {
            let mut v = (*good).clone();
            let (parent, key) = at.rsplit_once('/').unwrap();
            let node = v.pointer_mut(parent).unwrap();
            match node {
                Value::Object(o) => {
                    o.insert(key.into(), value.clone());
                }
                _ => panic!("{at}"),
            }
            assert!(!s.is_valid(&v), "{path} accepts {at} = {value}");
        }
    }
    let mut no_source = map.clone();
    no_source.as_object_mut().unwrap().remove("source");
    assert!(!schema(MAPPING).is_valid(&no_source));
}

/// Pointers of every node of a document.
fn pointers(v: &Value, at: String, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                let k = k.replace('~', "~0").replace('/', "~1");
                pointers(x, format!("{at}/{k}"), out);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                pointers(x, format!("{at}/{i}"), out);
            }
        }
        _ => {}
    }
    out.push(at);
}

/// Single-node changes of `v`: every node replaced by values of other types, every member
/// removed, an unknown member added to every object.
fn mutations(v: &Value) -> Vec<(String, Value)> {
    let mut at = vec![];
    pointers(v, String::new(), &mut at);
    let mut out = vec![];
    for p in at {
        for x in [
            json!(null),
            json!("x"),
            json!(7),
            json!(true),
            json!([]),
            json!({}),
        ] {
            let mut m = v.clone();
            *m.pointer_mut(&p).unwrap() = x.clone();
            out.push((format!("{p} = {x}"), m));
        }
        let mut m = v.clone();
        if let Some(Value::Object(o)) = m.pointer_mut(&p) {
            o.insert("noSuchMember".into(), json!(1));
            out.push((format!("{p} + noSuchMember"), m));
        }
        if let Some((parent, key)) = p.rsplit_once('/') {
            let mut m = v.clone();
            if let Some(Value::Object(o)) = m.pointer_mut(parent) {
                o.remove(&key.replace("~1", "/").replace("~0", "~"));
                out.push((format!("{p} removed"), m));
            }
        }
    }
    out
}

/// The schemas are as strict as the parsers: over every single-node change of the example
/// documents, whatever the schema accepts is decoded, and the reverse but for two leniencies.
#[test]
fn schemas_are_as_strict_as_the_parsers() {
    let (map, fix) = (schema(MAPPING), schema(FIXTURES));
    let (mut accepted, mut rejected) = (0, 0);
    let mut differ = vec![];
    let mut compare = |s: &Validator, v: &Value, parsed: bool, what: String| {
        let valid = s.is_valid(v);
        if valid {
            accepted += 1
        } else {
            rejected += 1
        }
        // serde reads an empty list as a record whose members all have defaults, and ignores
        // members next to the operand-free `{op: item}` and `{op: acc}`. Neither is a documented
        // form, so the schemas refuse them. The schemas never accept what a parser refuses.
        let lenient =
            !valid && parsed && (what.ends_with(" = []") || what.ends_with("/body + noSuchMember"));
        if valid != parsed && !lenient {
            differ.push(format!("{what}: schema {valid}, parser {parsed}"));
        }
    };
    for (p, doc) in documents() {
        let file = p.strip_prefix(repo()).unwrap().display().to_string();
        let case = file.contains("bench/cases");
        // One benchmark case per category: the cases of a category share their shape.
        if case && !file.contains("-3/") && !file.contains("cases/E") {
            continue;
        }
        if doc.get("mapping").is_some() {
            for (change, v) in mutations(&doc) {
                // Any version string decodes; the version is checked afterwards.
                if change.starts_with("/apiVersion") && v["apiVersion"].is_string() {
                    continue;
                }
                let parsed = serde_json::from_value::<MappingSpec>(v.clone()).is_ok();
                compare(&map, &v, parsed, format!("{file} {change}"));
            }
        } else if doc.get("fixtures").is_some() {
            for (change, v) in mutations(&doc) {
                if change.starts_with("/format") && v["format"].is_string() {
                    continue;
                }
                let parsed = serde_json::from_value::<FixtureFile>(v.clone()).is_ok();
                compare(&fix, &v, parsed, format!("{file} {change}"));
            }
        }
    }
    assert!(
        differ.is_empty(),
        "{} differences:\n{}",
        differ.len(),
        differ[..differ.len().min(20)].join("\n")
    );
    assert!(accepted > 500 && rejected > 2000, "{accepted} / {rejected}");
}

/// serde aliases are invisible to the derivation: every alias in the DSL sources must be
/// handled by `schemas::all`, and the documented alias works like its member.
#[test]
fn aliases_are_part_of_the_mapping_schema() {
    let text = std::fs::read_to_string(repo().join("schemas").join(MAPPING)).unwrap();
    for src in [
        include_str!("../../core/src/dsl.rs"),
        include_str!("../../core/src/schema.rs"),
    ] {
        for a in src.split("alias = \"").skip(1) {
            let alias = a.split('"').next().unwrap();
            assert!(text.contains(&format!("\"{alias}\": {{")), "alias {alias}");
        }
    }
    let s = schema(MAPPING);
    let doc = |branches: Value| {
        let mut e =
            json!({"op": "if", "cond": {"op": "lit", "value": true}, "then": {"op": "acc"}});
        for (k, v) in branches.as_object().unwrap() {
            e[k] = v.clone();
        }
        json!({"apiVersion": "contractlens.io/v1", "source": "a", "target": "b", "mode": "lens", "mapping": {"x": e}})
    };
    let lit = json!({"op": "lit", "value": 1});
    assert!(s.is_valid(&doc(json!({"else": lit}))));
    assert!(s.is_valid(&doc(json!({"otherwise": lit}))));
    assert!(!s.is_valid(&doc(json!({}))));
    assert!(!s.is_valid(&doc(json!({"else": lit, "otherwise": lit}))));
}
