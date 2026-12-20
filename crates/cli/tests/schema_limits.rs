//! The typed schema node budget (CL-NFR-02 "1000 nodes default; larger caps approved") is raised
//! only by an approved `schemaLimits` profile in the project file, and every revision imported
//! under it records the profile.
use contractlens_engine::project::Project;

fn project(extra: &str) -> (std::path::PathBuf, Project) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "cl-schema-limits-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let props: Vec<String> = (0..1001)
        .map(|i| format!(r#""f{i}":{{"type":"boolean"}}"#))
        .collect();
    std::fs::write(
        dir.join("wide.schema.json"),
        format!(
            r#"{{"title":"Wide","type":"object","properties":{{{}}}}}"#,
            props.join(",")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("contractlens.yaml"),
        format!("apiVersion: contractlens.io/v1\nkind: Project\nname: p\n{extra}"),
    )
    .unwrap();
    let p = Project::open(&dir.join("contractlens.yaml")).unwrap();
    (dir, p)
}

#[test]
fn approved_schema_limits_profile_raises_the_typed_node_budget() {
    let (dir, p) = project("");
    let e = p
        .import_file(&dir.join("wide.schema.json"), None, false)
        .unwrap_err();
    assert!(
        e.diagnostics.iter().any(|d| d.code == "LIMIT_NODES"),
        "{e:?}"
    );
    let (dir, p) = project(
        "schemaLimits: {maxSchemaNodes: 2000, approvedBy: data-owner, reason: wide ERP table}\n",
    );
    let s = p
        .import_file(&dir.join("wide.schema.json"), None, false)
        .unwrap();
    let d = s
        .diagnostics
        .iter()
        .find(|d| d.code == "SCHEMA_LIMITS_PROFILE")
        .unwrap();
    assert!(d.message.contains("2000") && d.message.contains("data-owner"));
    // A profile without an approver is refused.
    let (dir, p) = project("schemaLimits: {maxSchemaNodes: 2000, approvedBy: ''}\n");
    let e = p
        .import_file(&dir.join("wide.schema.json"), None, false)
        .unwrap_err();
    assert!(
        e.diagnostics
            .iter()
            .any(|d| d.code == "LIMITS_PROFILE_UNAPPROVED"),
        "{e:?}"
    );
}
