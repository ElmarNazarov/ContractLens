//! CL-T-03 / CL-NFR-05: OAS 3.0 `nullable` is not a keyword in OpenAPI 3.1, so a mapping that
//! writes null into `{type: string, nullable: true}` of an OAS 3.1 target is never PROVED valid;
//! the same schema in an OAS 3.0 document accepts null.
use contractlens_engine::project::Project;
use contractlens_engine::{VerifyOptions, check, solver, verify_irs};
use contractlens_verify::{Profile, Status};

const SOURCE: &str = r#"{"title":"Src","type":"object","additionalProperties":false,"required":["n"],"properties":{"n":{"type":["string","null"]}}}"#;
const MAPPING: &str = "apiVersion: contractlens.io/v1\nname: copy\nsource: src#Src\ntarget: tgt#R\nmode: preserve_selected\npreserve: [n]\nmapping:\n  n: {op: field, path: n}\n";

fn target(version: &str) -> String {
    format!(
        "openapi: {version}\ninfo: {{title: t, version: '1'}}\npaths: {{}}\ncomponents:\n  schemas:\n    R:\n      type: object\n      additionalProperties: false\n      required: [n]\n      properties:\n        n: {{type: string, nullable: true}}\n"
    )
}

fn target_validity(version: &str) -> (Status, bool) {
    let dir = std::env::temp_dir().join(format!(
        "cl-oas31-{}-{}",
        version.replace('.', "_"),
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join("schemas")).unwrap();
    std::fs::write(dir.join("schemas/src.schema.json"), SOURCE).unwrap();
    std::fs::write(dir.join("schemas/tgt.openapi.yaml"), target(version)).unwrap();
    std::fs::write(dir.join("copy.yaml"), MAPPING).unwrap();
    std::fs::write(
        dir.join("contractlens.yaml"),
        "apiVersion: contractlens.io/v1\nkind: Project\nname: p\nschemas:\n  src: {file: schemas/src.schema.json}\n  tgt: {file: schemas/tgt.openapi.yaml, format: openapi}\n",
    )
    .unwrap();
    let p = Project::open(&dir.join("contractlens.yaml")).unwrap();
    let c = check(&p, &dir.join("copy.yaml")).unwrap();
    let ir = c.ir().unwrap().clone();
    let s = solver();
    let report = verify_irs(
        s.as_ref(),
        &[ir],
        &VerifyOptions {
            profile: Profile::default(),
            samples: 50,
            keep_smt: false,
        },
    );
    let r = report.result("target_validity").expect("target_validity");
    (r.status, s.is_some())
}

#[test]
fn null_into_an_oas31_nullable_keyword_target_is_never_proved() {
    let (st, _) = target_validity("3.1.0");
    assert_ne!(st, Status::Proved);
    // Control: OAS 3.0 honours `nullable` on a schema with a type.
    let (st, have_solver) = target_validity("3.0.3");
    if have_solver {
        assert_eq!(st, Status::Proved);
    } else {
        eprintln!("skipping the OAS 3.0 control: no SMT solver (set CONTRACTLENS_SOLVER=z3)");
    }
}
