//! Parse and type-check arbitrary mapping text against a small fixed schema: diagnostics are
//! fine, panics are not.
#![no_main]
use contractlens_core::dsl::{attach_spans, parse_mapping};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use libfuzzer_sys::fuzz_target;

fn schema(name: &str) -> SchemaIr {
    let mut s = SchemaIr::new(name, "fuzz", "1", format!("sha256:{name}"));
    s.entities.insert(
        "E".into(),
        Ty::Record {
            fields: vec![
                Field::new("a", Ty::int(), true, false),
                Field::new("s", Ty::string(), false, true),
                Field::new(
                    "d",
                    Ty::Decimal {
                        precision: 18,
                        scale: 2,
                        min: None,
                        max: None,
                        max_fraction_digits: None,
                    },
                    true,
                    false,
                ),
            ],
            closed: true,
        },
    );
    s
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok((spec, parsed)) = parse_mapping(text, &Limits::for_mappings()) {
        let (s, t) = (schema("s"), schema("t"));
        let (ir, mut d) = compile(&CompileInput {
            spec: &spec,
            source: &s,
            target: &t,
        });
        attach_spans(&parsed, &mut d);
        if let Some(ir) = ir {
            assert!(ir.validate().is_ok(), "compiler output must validate");
        }
    }
});
