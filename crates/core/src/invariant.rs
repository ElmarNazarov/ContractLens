//! Declared semantic invariants and preserved relations R(x, f(x)) (CL-FR-10, CL-FR-21, spec
//! §8.1 "preserved field/semantic relation: f respects approved invariant R(x, f(x))").
//!
//! Injectivity (the collision obligation) only says that a preserved value can be recovered
//! from the output; it does not say that the output *carries* it: a mapping that swaps two
//! fields of the same type, or writes `amount * 2`, keeps every collision obligation. An
//! invariant states the intended relation itself. Both forms compile to one boolean IR
//! expression over the record `{src: <source value>, out: <mapping output>}`:
//!
//! * `invariants: [{name, expr}]`: `expr` reads `src.<path>` and `out.<path>`;
//! * `preserve: [{path, to, relation}]`: `exact` (`out.to == src.path`), `minorUnits: s`
//!   (`out.to == exact_minor_units(src.path, s)`), `enumMap: {..}` (`out.to ==
//!   map_enum(src.path)`, a total case map) or `equiv` (same approved equivalence class).
//!
//! An invariant holds for an input when it evaluates, without error, to `true`; missing, null,
//! false and evaluation errors are violations. The verifier proves it over the legal domain
//! (`invariant:<name>` / `relation:<path>` obligations) or reports a replayed counterexample.
use crate::diag::Diagnostic;
use crate::dsl::{Expr, MappingSpec, Relation};
use crate::ir::InvariantIr;
use crate::schema::{Field, Ty};
use crate::typecheck::Checker;
use crate::value::path_of;
use std::collections::{BTreeMap, BTreeSet};

/// The record type invariant expressions are checked against.
pub fn operand_type(src: &Ty, tgt: &Ty) -> Ty {
    Ty::Record {
        fields: vec![
            Field::new(InvariantIr::SRC, src.clone(), true, false),
            Field::new(InvariantIr::OUT, tgt.clone(), true, false),
        ],
        closed: true,
    }
}

fn field(side: &str, path: &str) -> Box<Expr> {
    Box::new(Expr::Field {
        path: format!("{side}.{path}"),
    })
}

fn enum_values(t: &Ty, path: &str) -> Option<Vec<String>> {
    let mut cur = t;
    for seg in path_of(path) {
        let Ty::Record { fields, .. } = cur else {
            return None;
        };
        cur = &fields.iter().find(|f| f.name == seg)?.ty;
    }
    match cur {
        Ty::Enum { values } => Some(values.clone()),
        _ => None,
    }
}

/// Representative of a value under approved equivalence classes (the class's first member).
fn class_map(values: &[String], classes: &[Vec<String>]) -> BTreeMap<String, String> {
    values
        .iter()
        .map(|v| {
            let rep = classes
                .iter()
                .find(|c| c.contains(v))
                .and_then(|c| c.first())
                .unwrap_or(v);
            (v.clone(), rep.clone())
        })
        .collect()
}

/// Compile the declared invariants and preserved relations of `spec` against the legal source
/// domain `src` and target validity `tgt`. Errors go to `diags`.
pub fn compile_invariants(
    spec: &MappingSpec,
    src: &Ty,
    tgt: &Ty,
    diags: &mut Vec<Diagnostic>,
) -> Vec<InvariantIr> {
    let env = operand_type(src, tgt);
    let mut out = vec![];
    let mut ids = BTreeSet::new();
    let mut add = |id: String,
                   at: String,
                   expr: &Expr,
                   rationale: Option<String>,
                   diags: &mut Vec<Diagnostic>| {
        if !ids.insert(id.clone()) {
            diags.push(Diagnostic::error(
                "DSL_INVARIANT",
                &at,
                format!("'{id}' is declared twice"),
            ));
            return;
        }
        let mut ck = Checker::new(&env, None);
        let node = ck.check(expr, &format!("{at}/expr"));
        let failed = ck
            .diags
            .iter()
            .any(|d| d.severity == crate::diag::Severity::Error);
        for d in &mut ck.diags {
            if d.code == "TYPE_OPERAND_MAY_BE_ABSENT" {
                // The checker's text speaks about the mapping's totality.
                d.message =
                    "an operand may be missing/null; the invariant then counts as violated".into();
            }
        }
        diags.append(&mut ck.diags);
        let Some(node) = node else {
            if !failed {
                diags.push(Diagnostic::error(
                    "DSL_INVARIANT",
                    &at,
                    "the invariant could not be type-checked",
                ));
            }
            return;
        };
        if node.ty != Ty::Bool {
            diags.push(Diagnostic::error(
                "DSL_INVARIANT",
                &at,
                format!(
                    "an invariant must be a boolean expression over src.<path> and out.<path>, not {}",
                    node.ty.kind_name()
                ),
            ));
            return;
        }
        out.push(InvariantIr {
            id,
            at,
            node,
            rationale,
        });
    };
    for (i, inv) in spec.invariants.iter().enumerate() {
        let at = format!("/invariants/{i}");
        let name = inv.name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            diags.push(Diagnostic::error(
                "DSL_INVARIANT",
                &at,
                "an invariant needs a name without whitespace",
            ));
            continue;
        }
        add(
            format!("invariant:{name}"),
            at,
            &inv.expr,
            inv.rationale.clone(),
            diags,
        );
    }
    for (i, item) in spec.preserve.iter().enumerate() {
        let p = item.spec();
        let at = format!("/preserve/{i}");
        let Some(to) = &p.to else {
            if p.relation.is_some() {
                diags.push(Diagnostic::error(
                    "DSL_RELATION",
                    &at,
                    "a relation needs `to`, the target path it relates the preserved path to",
                ));
            }
            continue;
        };
        let rel = p.relation.clone().unwrap_or(Relation::Exact);
        let expr = match &rel {
            Relation::Exact => Expr::Eq {
                a: field(InvariantIr::OUT, to),
                b: field(InvariantIr::SRC, &p.path),
            },
            Relation::MinorUnits(scale) => Expr::Eq {
                a: field(InvariantIr::OUT, to),
                b: Box::new(Expr::ExactMinorUnits {
                    value: field(InvariantIr::SRC, &p.path),
                    scale: *scale,
                }),
            },
            Relation::EnumMap(cases) => Expr::Eq {
                a: field(InvariantIr::OUT, to),
                b: Box::new(Expr::MapEnum {
                    value: field(InvariantIr::SRC, &p.path),
                    cases: cases.clone(),
                    default: None,
                }),
            },
            Relation::Equiv => {
                let Some(classes) = &p.equiv else {
                    diags.push(Diagnostic::error(
                        "DSL_RELATION",
                        &at,
                        "relation `equiv` needs the approved equivalence classes (`equiv`) of this entry",
                    ));
                    continue;
                };
                let (Some(sv), Some(tv)) = (enum_values(src, &p.path), enum_values(tgt, to)) else {
                    diags.push(Diagnostic::error(
                        "DSL_RELATION",
                        &at,
                        "relation `equiv` relates an enum source field to an enum target field",
                    ));
                    continue;
                };
                Expr::Eq {
                    a: Box::new(Expr::MapEnum {
                        value: field(InvariantIr::SRC, &p.path),
                        cases: class_map(&sv, classes),
                        default: None,
                    }),
                    b: Box::new(Expr::MapEnum {
                        value: field(InvariantIr::OUT, to),
                        cases: class_map(&tv, classes),
                        default: None,
                    }),
                }
            }
        };
        add(
            format!("relation:{}", p.path),
            at,
            &expr,
            p.rationale.clone(),
            diags,
        );
    }
    out
}
