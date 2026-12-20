//! Drift reports, per affected change, the verification obligations it can invalidate and the
//! mapping nodes that read or write the changed path (CL-FR-26); meaning-only annotation
//! changes need re-verification, a PII change affects mappings that keep a complement, and the
//! check stays bounded on large reference graphs (CL-NFR-02).
use contractlens_core::ir::ComplementIr;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_engine::project::Project;
use contractlens_engine::{drift_check, exit};
use contractlens_import::drift::Impact;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/null-missing")
}

fn project() -> Project {
    Project::open(&example().join("contractlens.yaml")).unwrap()
}

fn ir() -> contractlens_core::ir::TransformIr {
    let dir = example();
    let checked =
        contractlens_engine::check(&project(), &dir.join("mappings/collapse.yaml")).unwrap();
    checked.ir().unwrap().clone()
}

fn load(p: &Project, name: &str, text: String) -> SchemaIr {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "cl-drift-ob-{}-{}.schema.json",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&tmp, text).unwrap();
    let mut s = p.import_file(&tmp, None, false).unwrap();
    let _ = std::fs::remove_file(&tmp);
    s.name = name.into();
    s
}

fn schema(file: &str) -> String {
    std::fs::read_to_string(example().join("schemas").join(file)).unwrap()
}

const MIDDLE: &str = r#""middle_name": {"type": ["string", "null"], "description": "null = known to have none, absent = unknown"}"#;

#[test]
fn meaning_change_of_a_read_source_field_lists_source_obligations_and_nodes() {
    let p = project();
    let text = schema("crm.schema.json");
    assert!(text.contains(MIDDLE));
    let old = load(&p, "crm", text.clone());
    let new = load(
        &p,
        "crm",
        text.replace(
            MIDDLE,
            r#""middle_name": {"type": ["string", "null"], "x-meaning": "second given name"}"#,
        ),
    );
    let ir = ir();
    let r = drift_check(&old, &new, Some(&ir));
    assert_eq!(r.exit, exit::INCONCLUSIVE, "{:?}", r.affected);
    let i = r
        .impacted
        .iter()
        .find(|i| i.path == "middle_name" && i.kind == "annotation_changed")
        .unwrap_or_else(|| panic!("{:?}", r.impacted));
    assert_eq!(i.impact, Impact::Reverify);
    assert!(!i.breaking);
    assert!(i.role.contains("source"), "{}", i.role);
    for ob in ["domain_sat", "totality", "collision:middle_name"] {
        assert!(
            i.obligations.iter().any(|o| o == ob),
            "{ob}: {:?}",
            i.obligations
        );
    }
    assert!(
        !i.obligations.iter().any(|o| o == "collision:id"),
        "{:?}",
        i.obligations
    );
    assert!(
        i.nodes
            .iter()
            .any(|n| n.output == "middle_name" && !n.at.is_empty()),
        "{:?}",
        i.nodes
    );
    assert!(!i.nodes.iter().any(|n| n.output == "id"), "{:?}", i.nodes);
}

#[test]
fn narrowed_written_target_field_lists_target_validity() {
    let p = project();
    let text = schema("mailer.schema.json");
    let old = load(&p, "mailer", text.clone());
    let new = load(
        &p,
        "mailer",
        text.replacen(
            r#""middle_name": {"type": "string"}"#,
            r#""middle_name": {"type": "string", "maxLength": 5}"#,
            1,
        ),
    );
    let r = drift_check(&old, &new, Some(&ir()));
    assert_eq!(r.exit, exit::VIOLATION, "{:?}", r.affected);
    let i = r
        .impacted
        .iter()
        .find(|i| i.entity == "Recipient" && i.path == "middle_name")
        .unwrap_or_else(|| panic!("{:?}", r.impacted));
    assert!(i.breaking && i.role == "target", "{i:?}");
    assert!(i.obligations.iter().any(|o| o == "target_validity"));
    assert!(!i.obligations.iter().any(|o| o == "totality"));
    assert!(i.nodes.iter().any(|n| n.output == "middle_name"));
    // The impacted obligations are part of the serialized result (CLI --json, server).
    let v = serde_json::to_value(&r).unwrap();
    assert!(v["impacted"][0]["obligations"].is_array(), "{v}");
}

#[test]
fn pii_change_affects_mappings_that_keep_a_complement() {
    let p = project();
    let text = schema("crm.schema.json").replace(
        r#""id": {"type": "string"},"#,
        r#""id": {"type": "string"}, "nickname": {"type": "string"},"#,
    );
    let old = load(&p, "crm", text.clone());
    let new = load(
        &p,
        "crm",
        text.replace(
            r#""nickname": {"type": "string"}"#,
            r#""nickname": {"type": "string", "x-pii": true}"#,
        ),
    );
    // The mapping does not read `nickname`: unaffected without a complement.
    let plain = ir();
    let r = drift_check(&old, &new, Some(&plain));
    assert!(r.affected.is_empty(), "{:?}", r.affected);
    assert_eq!(r.exit, exit::OK);
    let mut with_complement = plain.clone();
    with_complement.complement = Some(ComplementIr {
        fields: vec![vec!["nickname".into()]],
        key: None,
        ttl_seconds: None,
        ty: Ty::Record {
            fields: vec![Field::new("nickname", Ty::string(), true, false)],
            closed: true,
        },
        sensitive: vec![],
    });
    let r = drift_check(&old, &new, Some(&with_complement));
    assert_eq!(r.exit, exit::VIOLATION, "{:?}", r.affected);
    assert!(
        r.impacted
            .iter()
            .any(|i| i.path == "nickname" && i.breaking && i.role.contains("source")),
        "{:?}",
        r.impacted
    );
}

#[test]
fn drift_check_on_a_large_fan_out_is_bounded() {
    let fan = |first: Ty| {
        let mut s = SchemaIr::new("fan", "jsonschema", "2020-12", "d".into());
        let big: Vec<Field> = (0..9000)
            .map(|i| {
                Field::new(
                    &format!("b{i}"),
                    if i == 0 { first.clone() } else { Ty::Bool },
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
        // 5000 referrers of a 9000-field definition: expanding them all would inline 45M type
        // nodes; the documents stay small enough to hash quickly in a debug build.
        for i in 0..5_000 {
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
    };
    let old = fan(Ty::Bool);
    let new = fan(Ty::string());
    let ir = ir();
    let t = Instant::now();
    let r = drift_check(&old, &new, Some(&ir));
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    // The unexamined part of the graph is a breaking schema-wide change, never "unaffected".
    assert!(r.diff.changes.iter().any(|c| c.kind == "diff_incomplete"));
    assert_eq!(r.exit, exit::VIOLATION);
}
