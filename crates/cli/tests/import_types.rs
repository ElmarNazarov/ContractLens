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

/// Entity `R` whose field `v` has the schema `v`, next to the definitions `defs`; as JSON Schema
/// and as OpenAPI of the given version.
fn js_defs(v: &str, defs: &str) -> String {
    format!(
        r#"{{"title":"R","type":"object","additionalProperties":false,"required":["v"],"properties":{{"v":{v}}},"$defs":{{{defs}}}}}"#
    )
}

fn oas(version: &str, v: &str, defs: &str) -> String {
    let sep = if defs.is_empty() { "" } else { "," };
    format!(
        r#"{{"openapi":"{version}","info":{{"title":"t","version":"1"}},"paths":{{}},"components":{{"schemas":{{"R":{{"type":"object","additionalProperties":false,"required":["v"],"properties":{{"v":{v}}}}}{sep}{defs}}}}}}}"#
    )
}

/// What a mapping between two schemas shows for an obligation: its status, or a compile error.
fn outcome(src: (&str, Format), tgt: (&str, Format), mapping: &str, id: &str) -> String {
    match run(src, tgt, mapping) {
        Ok(r) => {
            let o = r.result(id).unwrap();
            // A counterexample is a concrete input that the interpreter replayed.
            let replayed = o.witness.as_ref().is_some_and(|w| w.validated);
            assert_eq!(o.status == Status::Counterexample, replayed, "{o:#?}");
            format!("{:?}", o.status)
        }
        Err(e) => e.join(","),
    }
}

const FILL: &str = "{op: coalesce, value: {op: field, path: v}, on_null: {op: lit, value: a}}";

/// The source accepts `{"v": null}`, the target refuses it, and `FILL` maps null and "a" to "a".
#[test]
fn null_accepted_through_a_reference_reaches_the_proofs() {
    let tgt = js(r#"{"type":"string","maxLength":5}"#);
    let tgt = (tgt.as_str(), Format::JsonSchema);
    let d = "#/$defs";
    let c = "#/components/schemas";
    let maybe = r#""Maybe":{"type":["string","null"],"maxLength":5}"#;
    let maybe30 = r#""Maybe":{"type":"string","nullable":true,"maxLength":5}"#;
    let chain = |p: &str, m: &str| {
        format!(r#"{m},"A":{{"$ref":"{p}/B"}},"B":{{"allOf":[{{"$ref":"{p}/Maybe"}}]}}"#)
    };
    let mut wrong = vec![];
    for (name, src, f) in [
        (
            "ref",
            js_defs(&format!(r#"{{"$ref":"{d}/Maybe"}}"#), maybe),
            Format::JsonSchema,
        ),
        (
            "chain",
            js_defs(&format!(r#"{{"$ref":"{d}/A"}}"#), &chain(d, maybe)),
            Format::JsonSchema,
        ),
        (
            "allOf",
            js_defs(&format!(r#"{{"allOf":[{{"$ref":"{d}/Maybe"}}]}}"#), maybe),
            Format::JsonSchema,
        ),
        (
            "ref 3.0",
            oas("3.0.3", &format!(r#"{{"$ref":"{c}/Maybe"}}"#), maybe30),
            Format::OpenApi,
        ),
        (
            "allOf 3.0",
            oas(
                "3.0.3",
                &format!(r#"{{"allOf":[{{"$ref":"{c}/Maybe"}}]}}"#),
                maybe30,
            ),
            Format::OpenApi,
        ),
        (
            "chain 3.1",
            oas("3.1.0", &format!(r#"{{"$ref":"{c}/A"}}"#), &chain(c, maybe)),
            Format::OpenApi,
        ),
    ] {
        let copy = outcome((&src, f), tgt, COPY, "target_validity");
        let fill = outcome((&src, f), tgt, FILL, "collision:v");
        if copy != "Counterexample" || fill != "Counterexample" {
            wrong.push(format!("{name}: copy {copy}, fill {fill}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The source can be null; every target refuses null because one of its keywords does.
#[test]
fn null_is_refused_when_one_keyword_of_the_target_refuses_it() {
    let src = js(r#"{"type":["string","null"],"enum":["a","b",null]}"#);
    let mut wrong = vec![];
    for (name, tgt, f) in [
        (
            "enum",
            js(r#"{"type":["string","null"],"enum":["a","b"]}"#),
            Format::JsonSchema,
        ),
        (
            "type",
            js(r#"{"type":"string","enum":["a","b",null]}"#),
            Format::JsonSchema,
        ),
        (
            "enum 3.0",
            oas(
                "3.0.3",
                r#"{"type":"string","nullable":true,"enum":["a","b"]}"#,
                "",
            ),
            Format::OpenApi,
        ),
        (
            "type 3.0",
            oas("3.0.3", r#"{"type":"string","enum":["a","b",null]}"#, ""),
            Format::OpenApi,
        ),
        (
            "enum 3.1",
            oas(
                "3.1.0",
                r#"{"type":["string","null"],"enum":["a","b"]}"#,
                "",
            ),
            Format::OpenApi,
        ),
        (
            "both branches",
            js(r#"{"oneOf":[{"type":["string","null"],"enum":["a","b",null]},{"type":"null"}]}"#),
            Format::JsonSchema,
        ),
    ] {
        let copy = outcome(
            (&src, Format::JsonSchema),
            (&tgt, f),
            COPY,
            "target_validity",
        );
        if copy != "Counterexample" {
            wrong.push(format!("{name}: {copy}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let one = js(r#"{"type":["string","null"],"const":"a"}"#);
    let src = js(r#"{"type":["string","null"],"enum":["a",null]}"#);
    assert_eq!(
        outcome(
            (&src, Format::JsonSchema),
            (&one, Format::JsonSchema),
            COPY,
            "target_validity"
        ),
        "Counterexample"
    );
}

/// Null that the importer cannot settle never gives a proof on the target side.
#[test]
fn unsettled_null_of_the_target_is_unknown() {
    let src = js(r#"{"type":["string","null"]}"#);
    let tgt = js_defs(
        r##"{"$ref":"#/$defs/D"}"##,
        r#""D":{"type":["string","null"],"if":{"type":"null"},"then":false}"#,
    );
    assert_eq!(
        outcome(
            (&src, Format::JsonSchema),
            (&tgt, Format::JsonSchema),
            COPY,
            "target_validity"
        ),
        "Unknown"
    );
}

/// A schema with `properties` and no `type` accepts null as well: null reaches the proofs.
#[test]
fn an_object_schema_without_a_type_can_be_null() {
    let body = r#""additionalProperties":false,"required":["a"],"properties":{"a":{"type":"string","maxLength":5}}"#;
    let untyped = format!("{{{body}}}");
    let typed = format!(r#"{{"type":"object",{body}}}"#);
    let tgt = js(&typed);
    let mut wrong = vec![];
    for (name, src, f) in [
        ("inline", js(&untyped), Format::JsonSchema),
        (
            "ref",
            js_defs(r##"{"$ref":"#/$defs/D"}"##, &format!(r#""D":{untyped}"#)),
            Format::JsonSchema,
        ),
        ("3.0", oas("3.0.3", &untyped, ""), Format::OpenApi),
        ("3.1", oas("3.1.0", &untyped, ""), Format::OpenApi),
    ] {
        let got = outcome(
            (&src, f),
            (&tgt, Format::JsonSchema),
            COPY,
            "target_validity",
        );
        if got != "Counterexample" {
            wrong.push(format!("{name}: {got}"));
        }
        let r = run((&src, f), (&tgt, Format::JsonSchema), COPY).unwrap();
        if !r.assumptions.iter().any(|a| a.contains("without `type`")) {
            wrong.push(format!("{name}: the assumption is not listed"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The other way round nothing is lost: the target accepts what a typed source gives.
    let got = outcome(
        (&tgt, Format::JsonSchema),
        (&js(&untyped), Format::JsonSchema),
        COPY,
        "target_validity",
    );
    assert_eq!(got, "Proved");
}

/// The proofs are about records: a source whose whole record may be null says so in the report.
#[test]
fn a_record_that_may_be_null_is_listed_as_an_assumption() {
    let tgt = js(r#"{"type":"string"}"#);
    let record = |t: &str| {
        format!(
            r#"{{"title":"R","type":{t},"additionalProperties":false,"required":["v"],"properties":{{"v":{{"type":"string"}}}}}}"#
        )
    };
    for (t, listed) in [(r#"["object","null"]"#, true), (r#""object""#, false)] {
        let src = record(t);
        let r = run((&src, Format::JsonSchema), (&tgt, Format::JsonSchema), COPY).unwrap();
        let found = r.assumptions.iter().any(|a| a.contains("whole record"));
        assert_eq!(found, listed, "{t}: {:#?}", r.assumptions);
    }
}
