//! Nullable items, charsets and timestamp profiles from imported schemas in proofs (CL-FR-07,
//! CL-FR-19): what the source schema states is used as an assumption, what the target schema
//! states is checked or UNKNOWN, never dropped.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::limits::Limits;
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_import::{Format, ImportOptions, import};
use contractlens_verify::{EmpiricalStatus, Report, Solver, Status, Verifier};

/// Verify the mapping `mapping` between two imported schemas, or the compile error codes.
fn run(src: (&str, Format), tgt: (&str, Format), mapping: &str) -> Result<Report, Vec<String>> {
    let load = |n: &str, (text, f): (&str, Format)| {
        import(n, text, f, &ImportOptions::new()).unwrap_or_else(|d| panic!("{text}: {d:?}"))
    };
    let (s, t) = (load("s", src), load("t", tgt));
    let y = format!(
        "apiVersion: contractlens.io/v1\nsource: s#R\ntarget: t#R\nmode: preserve_selected\npreserve: [v]\nmapping: {{v: {mapping}}}\n"
    );
    let (spec, _) = parse_mapping(&y, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    let ir = ir.ok_or_else(|| d.iter().map(|x| x.code.clone()).collect::<Vec<_>>())?;
    let solver = Solver::from_env().expect("a z3 solver is required (set CONTRACTLENS_SOLVER)");
    Ok(Verifier::new(Some(&solver)).verify(&ir))
}

fn status(r: &Report, id: &str) -> Status {
    r.result(id)
        .unwrap_or_else(|| panic!("no obligation {id}: {:#?}", r.results))
        .status
}

fn js(v: &str) -> String {
    format!(
        r#"{{"title":"R","type":"object","additionalProperties":false,"required":["v"],"properties":{{"v":{v}}}}}"#
    )
}

const COPY: &str = "{op: field, path: v}";

#[test]
fn a_repeated_class_bounds_the_length_of_the_source() {
    let src = js(r#"{"type":"string","pattern":"^[A-Z]{3}$"}"#);
    let valid = |max: u32| {
        let tgt = js(&format!(r#"{{"type":"string","maxLength":{max}}}"#));
        let r = run((&src, Format::JsonSchema), (&tgt, Format::JsonSchema), COPY).unwrap();
        status(&r, "target_validity")
    };
    assert_eq!(valid(3), Status::Proved);
    assert_eq!(valid(2), Status::Counterexample);
}

#[test]
fn a_repeated_class_of_the_target_is_never_proved() {
    let tgt = js(r#"{"type":"string","pattern":"^[A-Z]{1,3}$"}"#);
    for (src, tested) in [
        (tgt.clone(), EmpiricalStatus::TestedPass),
        (
            js(r#"{"type":"string","minLength":1,"maxLength":3}"#),
            EmpiricalStatus::TestedFail,
        ),
    ] {
        let r = run((&src, Format::JsonSchema), (&tgt, Format::JsonSchema), COPY).unwrap();
        let o = r.result("target_validity").unwrap();
        assert_eq!(o.status, Status::Unknown, "{o:#?}");
        assert_eq!(o.empirical.as_ref().unwrap().status, tested, "{o:#?}");
    }
}

#[test]
fn null_items_must_be_handled_before_a_target_that_refuses_them() {
    let sdl = |item: &str| format!("type R {{ v: [{item}]! }}\n");
    let tgt = js(r#"{"type":"array","items":{"type":["integer","null"]}}"#);
    let (nullable, plain) = (sdl("Int"), sdl("Int!"));
    let r = run(
        (&nullable, Format::Graphql),
        (&tgt, Format::JsonSchema),
        COPY,
    )
    .unwrap();
    assert_eq!(status(&r, "target_validity"), Status::Proved);
    assert_eq!(status(&r, "collision:v"), Status::Proved);
    let e = run(
        (&nullable, Format::Graphql),
        (&plain, Format::Graphql),
        COPY,
    )
    .unwrap_err();
    assert!(e.contains(&"TYPE_INCOMPATIBLE".to_string()), "{e:?}");
    // Replacing null with a number is valid, but merges two source values.
    let fill = "{op: vmap, value: {op: field, path: v}, body: {op: coalesce, value: {op: item}, on_null: {op: lit, value: 0}}}";
    let r = run(
        (&nullable, Format::Graphql),
        (&plain, Format::Graphql),
        fill,
    )
    .unwrap();
    assert_eq!(status(&r, "target_validity"), Status::Proved);
    assert_eq!(status(&r, "collision:v"), Status::Counterexample);
    assert!(
        r.result("collision:v")
            .unwrap()
            .witness
            .as_ref()
            .unwrap()
            .validated
    );
}

#[test]
fn a_declared_timestamp_precision_is_not_widened() {
    let sql = |p: u32| format!("CREATE TABLE \"R\" (v timestamptz({p}) NOT NULL);");
    let (ms, us) = (sql(3), sql(6));
    let r = run((&ms, Format::SqlDdl), (&us, Format::SqlDdl), COPY).unwrap();
    assert_eq!(status(&r, "target_validity"), Status::Proved);
    let e = run((&us, Format::SqlDdl), (&ms, Format::SqlDdl), COPY).unwrap_err();
    assert!(e.contains(&"TYPE_INCOMPATIBLE".to_string()), "{e:?}");
    // The longest form with three digits is 2024-01-01T00:00:00.123+00:00.
    let text = |max: u32| js(&format!(r#"{{"type":"string","maxLength":{max}}}"#));
    for (max, st) in [(29, Status::Proved), (28, Status::Counterexample)] {
        let r = run(
            (&ms, Format::SqlDdl),
            (&text(max), Format::JsonSchema),
            COPY,
        )
        .unwrap();
        assert_eq!(status(&r, "target_validity"), st, "{max}");
    }
}
