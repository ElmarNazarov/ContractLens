//! Inverse synthesis (CL-FR-16). Only constructors with a known exact inverse are inverted:
//! field copy/rename, record construction, injective total `map_enum`, exact unit scaling
//! (`exact_minor_units` / `from_minor_units` / exact up-`rescale`), negation and addition of
//! a literal. A copy into a wider target type (integer into decimal, decimal into a larger
//! scale, enum/identifier/timestamp/date into string, enum into a larger enum) is inverted by
//! the matching exact conversion back (`exact_minor_units` scale 0, exact `rescale`,
//! `cast_exact`), which fails at runtime on values outside the source domain; the inverse laws
//! (`inverse_totality`) then decide whether the mapping is onto. Anything else yields "inverse
//! unavailable" — never a guessed inverse. The synthesized inverse is then type-checked and
//! verified like a user-provided one.
use crate::decimal::Rounding;
use crate::dsl::Expr;
use crate::schema::Ty;
use crate::value::path_of;
use std::collections::{BTreeMap, BTreeSet};

fn scale_of(e: &Expr, src: &Ty) -> Option<u32> {
    match e {
        Expr::Field { path } => src.field_at(&path_of(path))?.ty.scale(),
        Expr::Rescale { scale, .. }
        | Expr::FromMinorUnits { scale, .. }
        | Expr::ScaleRatio { scale, .. } => Some(*scale),
        Expr::ExactMinorUnits { .. } => Some(0),
        Expr::Neg { value } => scale_of(value, src),
        Expr::Add { a, b } | Expr::Sub { a, b } => Some(
            scale_of(a, src)
                .unwrap_or(0)
                .max(lit_scale(b).or(scale_of(b, src)).unwrap_or(0)),
        ),
        _ => None,
    }
}

fn lit_scale(e: &Expr) -> Option<u32> {
    if let Expr::Lit {
        value: serde_json::Value::Number(n),
        ..
    } = e
    {
        crate::decimal::parse_decimal(&n.to_string())
            .ok()
            .map(|x| x.1)
    } else {
        None
    }
}

fn is_int_source(e: &Expr, src: &Ty) -> bool {
    match e {
        Expr::Field { path } => matches!(
            src.field_at(&path_of(path)).map(|f| &f.ty),
            Some(Ty::Int { .. })
        ),
        Expr::ExactMinorUnits { .. } => true,
        Expr::Neg { value } => is_int_source(value, src),
        _ => false,
    }
}

/// Convert an accessor producing a decimal at some scale back to the representation of `inner`.
fn back_to(inner: &Expr, src: &Ty, acc: Expr) -> Option<Expr> {
    if is_int_source(inner, src) {
        Some(Expr::ExactMinorUnits {
            value: Box::new(acc),
            scale: 0,
        })
    } else {
        Some(Expr::Rescale {
            value: Box::new(acc),
            scale: scale_of(inner, src)?,
            rounding: Rounding::Exact,
        })
    }
}

/// Static type of a target accessor built from `field`/`get` steps, if it is one.
fn acc_ty<'t>(acc: &Expr, tgt: &'t Ty) -> Option<&'t Ty> {
    match acc {
        Expr::Field { path } => tgt.field_at(&path_of(path)).map(|f| &f.ty),
        Expr::Get { value, path } => acc_ty(value, tgt)?
            .field_at(&path_of(path))
            .map(|f| &f.ty),
        _ => None,
    }
}

/// The exact conversion of `acc` (of type `from`, the target side of a copy) back into the
/// source type `to`, or `None` when no exact back-conversion exists.
fn back_convert(acc: Expr, from: &Ty, to: &Ty) -> Option<Expr> {
    if crate::typecheck::assignable(from, to).is_ok() {
        return Some(acc);
    }
    let value = Box::new(acc);
    match (from, to) {
        (Ty::Decimal { .. }, Ty::Int { .. }) => Some(Expr::ExactMinorUnits { value, scale: 0 }),
        (Ty::Decimal { scale: t, .. }, Ty::Decimal { scale: s, .. }) if t > s => {
            Some(Expr::Rescale {
                value,
                scale: *s,
                rounding: Rounding::Exact,
            })
        }
        (f, t) if f.is_stringy() && t.is_stringy() => Some(Expr::CastExact {
            value,
            to: t.clone(),
        }),
        _ => None,
    }
}

/// Try to express source path `want` from target accessor `acc`, given forward expression `e`.
fn invert(e: &Expr, want: &[String], acc: Expr, src: &Ty, tgt: &Ty) -> Option<Expr> {
    match e {
        Expr::Field { path } if path_of(path) == want => {
            let from = acc_ty(&acc, tgt).cloned();
            match (from, src.field_at(want)) {
                (Some(from), Some(f)) => back_convert(acc, &from, &f.ty),
                _ => Some(acc),
            }
        }
        Expr::MapEnum {
            value,
            cases,
            default: None,
        } => {
            let outs: BTreeSet<&String> = cases.values().collect();
            if outs.len() != cases.len() {
                return None; // not injective
            }
            let rev: BTreeMap<String, String> =
                cases.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
            invert(
                value,
                want,
                Expr::MapEnum {
                    value: Box::new(acc),
                    cases: rev,
                    default: None,
                },
                src,
                tgt,
            )
        }
        Expr::ExactMinorUnits { value, scale } => {
            let back = back_to(
                value,
                src,
                Expr::FromMinorUnits {
                    value: Box::new(acc),
                    scale: *scale,
                },
            )?;
            invert(value, want, back, src, tgt)
        }
        Expr::FromMinorUnits { value, scale } => invert(
            value,
            want,
            Expr::ExactMinorUnits {
                value: Box::new(acc),
                scale: *scale,
            },
            src,
            tgt,
        ),
        Expr::Rescale { value, scale, .. } => {
            let s0 = scale_of(value, src)?;
            if *scale < s0 {
                return None; // down-scaling loses information
            }
            invert(value, want, back_to(value, src, acc)?, src, tgt)
        }
        Expr::Neg { value } => invert(
            value,
            want,
            Expr::Neg {
                value: Box::new(acc),
            },
            src,
            tgt,
        ),
        Expr::Add { a, b } if matches!(**b, Expr::Lit { .. }) => invert(
            a,
            want,
            Expr::Sub {
                a: Box::new(acc),
                b: b.clone(),
            },
            src,
            tgt,
        ),
        Expr::Add { a, b } if matches!(**a, Expr::Lit { .. }) => invert(
            b,
            want,
            Expr::Sub {
                a: Box::new(acc),
                b: a.clone(),
            },
            src,
            tgt,
        ),
        Expr::Sub { a, b } if matches!(**b, Expr::Lit { .. }) => invert(
            a,
            want,
            Expr::Add {
                a: Box::new(acc),
                b: b.clone(),
            },
            src,
            tgt,
        ),
        Expr::Record { fields } => {
            for (k, sub) in fields {
                if let Some(r) = invert(
                    sub,
                    want,
                    Expr::Get {
                        value: Box::new(acc.clone()),
                        path: k.clone(),
                    },
                    src,
                    tgt,
                ) {
                    return Some(r);
                }
            }
            None
        }
        _ => None,
    }
}

fn synth_path(
    mapping: &BTreeMap<String, Expr>,
    want: &[String],
    src: &Ty,
    tgt: &Ty,
) -> Option<Expr> {
    for (t, e) in mapping {
        if let Some(r) = invert(e, want, Expr::Field { path: t.clone() }, src, tgt) {
            return Some(r);
        }
    }
    // A record-typed source field may be rebuilt from its parts.
    if let Some(f) = src.field_at(want)
        && let Ty::Record { fields, .. } = &f.ty
    {
        if !f.required || f.nullable {
            return None; // presence of the whole record would not be recoverable
        }
        let mut out = BTreeMap::new();
        for sf in fields {
            let mut p = want.to_vec();
            p.push(sf.name.clone());
            out.insert(sf.name.clone(), synth_path(mapping, &p, src, tgt)?);
        }
        return Some(Expr::Record { fields: out });
    }
    None
}

/// Returns (inverse mapping source_field -> expr over target, source fields without inverse).
/// `tgt` is the target record type (needed to convert widened copies back exactly).
pub fn synthesize(
    mapping: &BTreeMap<String, Expr>,
    src: &Ty,
    tgt: &Ty,
    complement_fields: &[String],
) -> (BTreeMap<String, Expr>, Vec<String>) {
    let mut out = BTreeMap::new();
    let mut missing = vec![];
    let Ty::Record { fields, .. } = src else {
        return (out, vec!["<root>".into()]);
    };
    for f in fields {
        if complement_fields.contains(&f.name) {
            out.insert(
                f.name.clone(),
                Expr::Complement {
                    path: f.name.clone(),
                },
            );
            continue;
        }
        match synth_path(mapping, std::slice::from_ref(&f.name), src, tgt) {
            Some(e) => {
                out.insert(f.name.clone(), e);
            }
            None => missing.push(f.name.clone()),
        }
    }
    (out, missing)
}
