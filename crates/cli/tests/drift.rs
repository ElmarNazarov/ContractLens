//! Drift against a mapping: target changes that invalidate every output (a new required field,
//! an unwritten field becoming required, a record closing) affect the mapping even when the
//! mapping does not write the changed path.
use contractlens_engine::project::Project;
use contractlens_engine::{drift_check, exit};
use std::path::{Path, PathBuf};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/null-missing")
}

fn run(edit: impl Fn(&str) -> String) -> contractlens_engine::DriftResult {
    run2(|s| s.to_string(), edit)
}

/// Drift between two edited revisions of the example's target schema, against `collapse.yaml`.
fn run2(
    edit_old: impl Fn(&str) -> String,
    edit_new: impl Fn(&str) -> String,
) -> contractlens_engine::DriftResult {
    let dir = example();
    let p = Project::open(&dir.join("contractlens.yaml")).unwrap();
    let checked = contractlens_engine::check(&p, &dir.join("mappings/collapse.yaml")).unwrap();
    let ir = checked.ir().unwrap();
    let text = std::fs::read_to_string(dir.join("schemas/mailer.schema.json")).unwrap();
    let load = |t: String| {
        let tmp = std::env::temp_dir().join(format!(
            "cl-drift-{}-{}.schema.json",
            std::process::id(),
            rand_suffix()
        ));
        std::fs::write(&tmp, t).unwrap();
        let mut s = p.import_file(&tmp, None, false).unwrap();
        let _ = std::fs::remove_file(&tmp);
        // As the project resolves it, so the unedited revision matches the mapping's digest.
        s.name = "mailer".into();
        s
    };
    let old = load(edit_old(&text));
    let new = load(edit_new(&text));
    drift_check(&old, &new, Some(ir))
}

fn rand_suffix() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

#[test]
fn target_gaining_an_unwritten_required_field_is_breaking() {
    let r = run(|s| {
        s.replacen(
            r#""required": ["id", "middle_name"],
      "properties": {"id": {"type": "string"}, "middle_name": {"type": "string"}}"#,
            r#""required": ["id", "middle_name", "email"],
      "properties": {"id": {"type": "string"}, "middle_name": {"type": "string"}, "email": {"type": "string"}}"#,
            1,
        )
    });
    assert!(
        r.diff.changes.iter().any(|c| c.kind == "field_added"),
        "{:?}",
        r.diff.changes
    );
    assert!(!r.affected.is_empty(), "{:?}", r.affected);
    assert_eq!(r.exit, exit::VIOLATION);
}

#[test]
fn target_unwritten_optional_field_becoming_required_is_breaking() {
    let edit_old = |s: &str| {
        s.replacen(
            r#""properties": {"id": {"type": "string"}, "middle_name": {"type": "string"}}"#,
            r#""properties": {"id": {"type": "string"}, "middle_name": {"type": "string"}, "email": {"type": "string"}}"#,
            1,
        )
    };
    // Baseline: an optional unwritten target field does not affect the mapping.
    let r = run(edit_old);
    assert_eq!(r.exit, exit::OK, "{:?}", r.affected);
    let r = run2(edit_old, |s| {
        edit_old(s).replacen(
            r#""required": ["id", "middle_name"],"#,
            r#""required": ["id", "middle_name", "email"],"#,
            1,
        )
    });
    assert!(
        r.diff.changes.iter().any(|c| c.kind == "required_changed"),
        "{:?}",
        r.diff.changes
    );
    assert_eq!(r.exit, exit::VIOLATION, "{:?}", r.diff.changes);
}

#[test]
fn target_written_field_gaining_min_length_is_breaking() {
    let r = run(|s| {
        s.replacen(
            r#""properties": {"id": {"type": "string"}, "middle_name""#,
            r#""properties": {"id": {"type": "string", "minLength": 5}, "middle_name""#,
            1,
        )
    });
    assert_eq!(r.exit, exit::VIOLATION, "{:?}", r.diff.changes);
}

/// A declared invariant can read fields the mapping itself does not: a change to one of them
/// affects the mapping's results too (CL-FR-10, CL-FR-26).
#[test]
fn a_field_only_an_invariant_reads_is_affected_by_drift() {
    use contractlens_core::schema::{Field, SchemaIr, Ty};
    let schema = |name: &str, fields: &[(&str, i64)]| {
        let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
        let fields = fields
            .iter()
            .map(|(n, max)| {
                let ty = Ty::Int {
                    min: Some(0),
                    max: Some(*max),
                };
                Field::new(n, ty, true, false)
            })
            .collect();
        s.entities.insert(
            "E".into(),
            Ty::Record {
                fields,
                closed: true,
            },
        );
        s
    };
    let src = schema("a", &[("x", 9), ("limit", 9)]);
    let tgt = schema("b", &[("y", 20)]);
    let compiled = |invariants: &str| {
        let text = format!(
            "apiVersion: contractlens.io/v1\nsource: a#E\ntarget: b#E\nmode: preserve_selected\npreserve: [x]\n{invariants}mapping:\n  y: {{op: field, path: x}}\n"
        );
        let (spec, _) = contractlens_core::dsl::parse_mapping(
            &text,
            &contractlens_core::limits::Limits::for_mappings(),
        )
        .unwrap();
        let input = contractlens_core::typecheck::CompileInput {
            spec: &spec,
            source: &src,
            target: &tgt,
        };
        let (ir, d) = contractlens_core::typecheck::compile(&input);
        ir.unwrap_or_else(|| panic!("{d:#?}"))
    };
    let widened = schema("a", &[("x", 9), ("limit", 99)]);
    let without = drift_check(&src, &widened, Some(&compiled("")));
    assert_eq!(without.exit, exit::OK, "{:?}", without.affected);
    let ir = compiled(
        "invariants:\n  - {name: cap, expr: {op: le, a: {op: field, path: src.limit}, b: {op: lit, value: 9}}}\n",
    );
    let with = drift_check(&src, &widened, Some(&ir));
    assert_ne!(with.exit, exit::OK, "{:?}", with.diff.changes);
    assert!(
        with.affected.iter().any(|a| a.contains("limit")),
        "{:?}",
        with.affected
    );
}
