//! Import limits (CL-NFR-02): nesting bombs fail with LIMIT_DEPTH instead of exhausting the
//! stack, the typed schema node budget (default 1000) is separate from the raw parse budget and
//! is raised only by an approved schema limits profile, and reference checks and drift share a
//! total expansion budget.
use contractlens_core::diag::Severity;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_import::drift::{self, Impact};
use contractlens_import::{
    DEFAULT_MAX_SCHEMA_NODES, Format, ImportOptions, SchemaLimitsProfile, finalize, import,
};
use std::time::{Duration, Instant};

fn opts() -> ImportOptions {
    ImportOptions::new()
}

fn profile(n: usize) -> ImportOptions {
    let mut o = opts();
    o.schema_limits = Some(SchemaLimitsProfile {
        max_schema_nodes: n,
        approved_by: "schema-owner".into(),
        reason: Some("large ERP schema".into()),
    });
    o
}

fn codes(e: &[contractlens_core::diag::Diagnostic]) -> Vec<&str> {
    e.iter().map(|d| d.code.as_str()).collect()
}

// ---------------------------------------------------------------- nesting bombs

#[test]
fn graphql_list_nesting_bomb_is_limit_depth() {
    let n = 100_000;
    let text = format!("type Q {{ f: {}Int{} }}", "[".repeat(n), "]".repeat(n));
    let e = import("g", &text, Format::Graphql, &opts()).unwrap_err();
    assert!(codes(&e).contains(&"LIMIT_DEPTH"), "{e:?}");
}

#[test]
fn graphql_nesting_within_the_limit_is_modeled() {
    let s = import("g", "type Q { f: [[Int!]!]! }", Format::Graphql, &opts()).unwrap();
    let Ty::Record { fields, .. } = &s.entities["Q"] else {
        panic!()
    };
    let Ty::Vector { item, .. } = &fields[0].ty else {
        panic!("{:?}", fields[0].ty)
    };
    assert!(matches!(**item, Ty::Vector { .. }), "{item:?}");
}

#[test]
fn odata_collection_nesting_bomb_is_limit_depth() {
    let n = 100_000;
    let ty = format!("{}Edm.String{}", "Collection(".repeat(n), ")".repeat(n));
    let text = format!(
        r#"<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx"><edmx:DataServices><Schema Namespace="N" xmlns="http://docs.oasis-open.org/odata/ns/edm"><EntityType Name="E"><Property Name="p" Type="{ty}" Nullable="false"/></EntityType></Schema></edmx:DataServices></edmx:Edmx>"#
    );
    let e = import("o", &text, Format::Odata, &opts()).unwrap_err();
    assert!(codes(&e).contains(&"LIMIT_DEPTH"), "{e:?}");
    let d = e.iter().find(|d| d.code == "LIMIT_DEPTH").unwrap();
    assert_eq!(d.path, "E/p");
    assert_eq!(d.span.as_ref().map(|s| s.line), Some(1));
}

#[test]
fn chained_approved_remote_refs_carry_depth() {
    // Every approved document refers to the next one: the chain is bounded by the depth limit
    // (as nesting is), never by the stack.
    let n = 200;
    let mut o = opts();
    for i in 0..n {
        let text = format!(r#"{{"$ref": "https://ex.test/{}.json"}}"#, i + 1);
        o.approved_refs.insert(
            format!("https://ex.test/{i}.json"),
            (
                contractlens_core::digest::sha256(text.as_bytes()),
                text.clone(),
            ),
        );
    }
    let root =
        r#"{"title":"R","type":"object","properties":{"a":{"$ref":"https://ex.test/0.json"}}}"#;
    let s = import("j", root, Format::JsonSchema, &o).unwrap();
    assert!(
        s.diagnostics.iter().any(|d| d.code == "LIMIT_DEPTH"),
        "{:?}",
        s.diagnostics
    );
}

// ---------------------------------------------------------------- typed node budget

/// A document of `n` scalar fields in each format.
fn wide(format: Format, n: usize) -> String {
    let names: Vec<String> = (0..n).map(|i| format!("f{i}")).collect();
    match format {
        Format::JsonSchema => {
            let props: Vec<String> = names
                .iter()
                .map(|f| format!(r#""{f}":{{"type":"boolean"}}"#))
                .collect();
            format!(
                r#"{{"title":"R","type":"object","properties":{{{}}}}}"#,
                props.join(",")
            )
        }
        Format::OpenApi => {
            let props: Vec<String> = names
                .iter()
                .map(|f| format!(r#""{f}":{{"type":"boolean"}}"#))
                .collect();
            format!(
                r#"{{"openapi":"3.1.0","components":{{"schemas":{{"R":{{"type":"object","properties":{{{}}}}}}}}}}}"#,
                props.join(",")
            )
        }
        Format::Graphql => {
            let fields: Vec<String> = names.iter().map(|f| format!("{f}: Boolean")).collect();
            format!("type R {{ {} }}", fields.join(" "))
        }
        Format::SqlDdl => {
            let cols: Vec<String> = names.iter().map(|f| format!("{f} boolean")).collect();
            format!("CREATE TABLE r ({});", cols.join(", "))
        }
        Format::Odata => {
            let props: Vec<String> = names
                .iter()
                .map(|f| format!(r#"<Property Name="{f}" Type="Edm.Boolean"/>"#))
                .collect();
            format!(
                r#"<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx"><edmx:DataServices><Schema Namespace="N" xmlns="http://docs.oasis-open.org/odata/ns/edm"><ComplexType Name="R">{}</ComplexType></Schema></edmx:DataServices></edmx:Edmx>"#,
                props.join("")
            )
        }
        Format::Csv => {
            let cols: Vec<String> = names.iter().map(|f| format!("{f}:bool")).collect();
            format!("{}\n", cols.join(","))
        }
        Format::SchemaIr => unreachable!(),
    }
}

#[test]
fn typed_node_budget_applies_to_every_format_and_an_approved_profile_raises_it() {
    assert_eq!(DEFAULT_MAX_SCHEMA_NODES, 1000);
    for f in [
        Format::JsonSchema,
        Format::OpenApi,
        Format::Graphql,
        Format::SqlDdl,
        Format::Odata,
        Format::Csv,
    ] {
        let text = wide(f, 1001);
        let e = import("w", &text, f, &opts()).unwrap_err();
        assert!(codes(&e).contains(&"LIMIT_NODES"), "{f:?}: {e:?}");
        let s = import("w", &text, f, &profile(2000)).unwrap_or_else(|e| panic!("{f:?}: {e:?}"));
        // The approved profile is recorded in the revision (and so in its digest).
        let d = s
            .diagnostics
            .iter()
            .find(|d| d.code == "SCHEMA_LIMITS_PROFILE")
            .unwrap_or_else(|| panic!("{f:?}"));
        assert_eq!(d.severity, Severity::Info);
        assert!(d.message.contains("2000") && d.message.contains("schema-owner"));
        // Within the default budget no profile is needed.
        import("w", &wide(f, 100), f, &opts()).unwrap_or_else(|e| panic!("{f:?}: {e:?}"));
    }
}

#[test]
fn limits_profile_must_be_approved_and_bounded() {
    let text = wide(Format::JsonSchema, 10);
    let mut o = profile(2000);
    o.schema_limits.as_mut().unwrap().approved_by = " ".into();
    let e = import("w", &text, Format::JsonSchema, &o).unwrap_err();
    assert_eq!(codes(&e), ["LIMITS_PROFILE_UNAPPROVED"]);
    let e = import("w", &text, Format::JsonSchema, &profile(0)).unwrap_err();
    assert_eq!(codes(&e), ["LIMITS_PROFILE_INVALID"]);
    let e = import("w", &text, Format::JsonSchema, &profile(10_000_000)).unwrap_err();
    assert_eq!(codes(&e), ["LIMITS_PROFILE_INVALID"]);
}

#[test]
fn ref_chain_of_33_definitions_is_opaque_with_schema_ref() {
    let defs: Vec<String> = (0..33)
        .map(|i| {
            if i < 32 {
                format!(
                    r##""D{i}":{{"type":"object","properties":{{"n":{{"$ref":"#/$defs/D{}"}}}}}}"##,
                    i + 1
                )
            } else {
                format!(r#""D{i}":{{"type":"boolean"}}"#)
            }
        })
        .collect();
    let text = format!(
        r##"{{"title":"R","type":"object","properties":{{"d":{{"$ref":"#/$defs/D0"}}}},"$defs":{{{}}}}}"##,
        defs.join(",")
    );
    let s = import("j", &text, Format::JsonSchema, &opts()).unwrap();
    let r = s.resolve_entity(Some("R")).unwrap();
    assert!(
        r.opaque_parts()
            .iter()
            .any(|(_, why)| why.starts_with("reference depth")),
        "{r:?}"
    );
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "SCHEMA_REF" && d.path.starts_with("R/")),
        "{:?}",
        s.diagnostics
    );
}

// ---------------------------------------------------------------- expansion budget

/// 50k entities that all reach one large record: expanding every entity in full would take
/// hundreds of millions of steps.
/// `Big` (9000 fields) referenced by `referrers` entities: expanding every referrer would inline
/// `referrers` x 9001 type nodes, far beyond the total expansion budget.
fn fan_out(big_field_kind: Ty, referrers: usize) -> SchemaIr {
    let mut s = SchemaIr::new("fan", "jsonschema", "2020-12", "d".into());
    let big: Vec<Field> = (0..9000)
        .map(|i| {
            Field::new(
                &format!("b{i}"),
                if i == 0 {
                    big_field_kind.clone()
                } else {
                    Ty::Bool
                },
                true,
                false,
            )
        })
        .collect();
    s.entities.insert(
        "Big".into(),
        Ty::Record {
            fields: big,
            closed: true,
        },
    );
    for i in 0..referrers {
        s.entities.insert(
            format!("E{i:05}"),
            Ty::Record {
                fields: vec![Field::new(
                    "big",
                    Ty::Ref { name: "Big".into() },
                    true,
                    false,
                )],
                closed: true,
            },
        );
    }
    s
}

#[test]
fn fan_out_reference_checks_stop_at_the_total_budget() {
    let s = fan_out(Ty::Bool, 50_000);
    let t = Instant::now();
    let s = finalize(s, &profile(200_000)).unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "SCHEMA_EXPANSION_BUDGET"),
        "{:?}",
        s.diagnostics.iter().map(|d| &d.code).collect::<Vec<_>>()
    );
}

#[test]
fn fan_out_drift_is_bounded_and_never_reports_no_change() {
    // 5000 referrers: unbounded, the comparison would expand 45M type nodes; the documents stay
    // small enough that hashing them (the revision digests) is cheap in a debug build.
    let a = fan_out(Ty::Bool, 5_000);
    let b = fan_out(
        Ty::Int {
            min: Some(0),
            max: Some(1),
        },
        5_000,
    );
    let t = Instant::now();
    let d = drift::diff(&a, &b);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    // The changed definition itself is reported; the entities the budget left unexamined are
    // reported as one breaking change instead of silently being "unchanged".
    assert!(
        d.changes
            .iter()
            .any(|c| c.entity == "Big" && c.kind == "type_changed"),
        "{:?}",
        d.changes.iter().take(5).collect::<Vec<_>>()
    );
    let inc = d
        .changes
        .iter()
        .find(|c| c.kind == "diff_incomplete")
        .expect("diff_incomplete");
    assert_eq!(inc.impact, Impact::Breaking);
    // Identical revisions are compared without expanding anything.
    let t = Instant::now();
    assert!(drift::diff(&a, &a).changes.is_empty());
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn drift_expands_only_entities_that_reach_a_change() {
    let base = r##"{"title":"R","type":"object","properties":{"a":{"$ref":"#/$defs/A"},"b":{"$ref":"#/$defs/B"}},
      "$defs":{"A":{"type":"object","properties":{"x":{"type":"string","maxLength":5}}},"B":{"type":"object","properties":{"y":{"type":"boolean"}}}}}"##;
    let a = import("a", base, Format::JsonSchema, &opts()).unwrap();
    let b = import(
        "b",
        &base.replace(r#""maxLength":5"#, r#""maxLength":3"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    let d = drift::diff(&a, &b);
    let ents: Vec<&str> = d.changes.iter().map(|c| c.entity.as_str()).collect();
    // A (changed) and R (reaches A) are reported; B is untouched.
    assert!(ents.contains(&"A") && ents.contains(&"R"), "{ents:?}");
    assert!(!ents.contains(&"B"), "{ents:?}");
    assert!(d.changes.iter().all(|c| c.kind != "diff_incomplete"));
}

/// Fields are matched by name through an index: comparing five 9500-field records (one changed
/// field each, all within the expansion budgets) is linear, not 9e8 name comparisons.
#[test]
fn wide_record_drift_is_linear() {
    let wide = |last: Ty| {
        let mut s = SchemaIr::new("w", "jsonschema", "2020-12", "d".into());
        for e in 0..5 {
            let fields: Vec<Field> = (0..9_500)
                .map(|i| {
                    Field::new(
                        &format!("f{i}"),
                        if i == 9_499 { last.clone() } else { Ty::Bool },
                        true,
                        false,
                    )
                })
                .collect();
            s.entities.insert(
                format!("W{e}"),
                Ty::Record {
                    fields,
                    closed: true,
                },
            );
        }
        s
    };
    let (a, b) = (wide(Ty::Bool), wide(Ty::string()));
    let t = Instant::now();
    let d = drift::diff(&a, &b);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert_eq!(d.changes.len(), 5, "{:?}", d.changes);
    assert!(
        d.changes
            .iter()
            .all(|c| c.path == "f9499" && c.kind == "type_changed")
    );
}
