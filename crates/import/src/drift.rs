//! Semantic schema diff (CL-FR-26): required/nullable, enum values, ranges, decimal scale,
//! cardinality, string length, added/removed fields and type changes. Each change carries an
//! impact class; nothing is auto-approved, the caller re-verifies affected obligations.
use contractlens_core::decimal::parse_decimal;
use contractlens_core::schema::{SchemaIr, Ty};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Impact {
    /// Values legal before are no longer accepted, or meaning changed.
    Breaking,
    /// Fewer values are possible (as a source this shrinks the domain).
    Narrowing,
    /// More values are possible (as a source this may break preservation).
    Widening,
    /// Annotation-only or cosmetic change.
    Neutral,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Change {
    pub entity: String,
    pub path: String,
    pub kind: String,
    pub impact: Impact,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiff {
    pub before_digest: String,
    pub after_digest: String,
    pub changes: Vec<Change>,
}

impl SchemaDiff {
    pub fn changed_paths(&self) -> Vec<String> {
        self.changes
            .iter()
            .filter(|c| c.impact != Impact::Neutral)
            .map(|c| c.path.clone())
            .collect()
    }
}

fn j<T: Serialize>(v: &T) -> serde_json::Value {
    serde_json::to_value(v).unwrap_or_default()
}

fn dec_cmp(a: &Option<String>, b: &Option<String>) -> Option<std::cmp::Ordering> {
    let pa = a.as_ref().and_then(|x| parse_decimal(x).ok())?;
    let pb = b.as_ref().and_then(|x| parse_decimal(x).ok())?;
    let s = pa.1.max(pb.1);
    let x = contractlens_core::decimal::rescale_exact(pa.0, pa.1, s)?;
    let y = contractlens_core::decimal::rescale_exact(pb.0, pb.1, s)?;
    Some(x.cmp(&y))
}

fn diff_ty(entity: &str, path: &str, a: &Ty, b: &Ty, out: &mut Vec<Change>) {
    macro_rules! push {
        ($kind:expr, $impact:expr, $before:expr, $after:expr) => {
            out.push(Change {
                entity: entity.into(),
                path: path.into(),
                kind: $kind.into(),
                impact: $impact,
                before: $before,
                after: $after,
            })
        };
    }
    match (a, b) {
        (
            Ty::Record {
                fields: fa,
                closed: ca,
            },
            Ty::Record {
                fields: fb,
                closed: cb,
            },
        ) => {
            for f in fa {
                let p = if path.is_empty() {
                    f.name.clone()
                } else {
                    format!("{path}.{}", f.name)
                };
                match fb.iter().find(|x| x.name == f.name) {
                    None => out.push(Change {
                        entity: entity.into(),
                        path: p,
                        kind: "field_removed".into(),
                        impact: Impact::Breaking,
                        before: j(&f.ty),
                        after: serde_json::Value::Null,
                    }),
                    Some(g) => {
                        if f.required != g.required {
                            out.push(Change {
                                entity: entity.into(),
                                path: p.clone(),
                                kind: "required_changed".into(),
                                impact: if g.required {
                                    Impact::Narrowing
                                } else {
                                    Impact::Widening
                                },
                                before: f.required.into(),
                                after: g.required.into(),
                            });
                        }
                        if f.nullable != g.nullable {
                            out.push(Change {
                                entity: entity.into(),
                                path: p.clone(),
                                kind: "nullable_changed".into(),
                                impact: if g.nullable {
                                    Impact::Widening
                                } else {
                                    Impact::Narrowing
                                },
                                before: f.nullable.into(),
                                after: g.nullable.into(),
                            });
                        }
                        if f.annotations != g.annotations {
                            let semantic = f.annotations.unit != g.annotations.unit
                                || f.annotations.dimension != g.annotations.dimension
                                || f.annotations.identity != g.annotations.identity;
                            out.push(Change {
                                entity: entity.into(),
                                path: p.clone(),
                                kind: "annotation_changed".into(),
                                impact: if semantic {
                                    Impact::Breaking
                                } else {
                                    Impact::Neutral
                                },
                                before: j(&f.annotations),
                                after: j(&g.annotations),
                            });
                        }
                        diff_ty(entity, &p, &f.ty, &g.ty, out);
                    }
                }
            }
            for g in fb {
                if !fa.iter().any(|x| x.name == g.name) {
                    let p = if path.is_empty() {
                        g.name.clone()
                    } else {
                        format!("{path}.{}", g.name)
                    };
                    out.push(Change {
                        entity: entity.into(),
                        path: p,
                        kind: "field_added".into(),
                        impact: if g.required {
                            Impact::Breaking
                        } else {
                            Impact::Widening
                        },
                        before: serde_json::Value::Null,
                        after: j(&g.ty),
                    });
                }
            }
            if ca != cb {
                push!(
                    "closedness_changed",
                    if *cb {
                        Impact::Narrowing
                    } else {
                        Impact::Widening
                    },
                    (*ca).into(),
                    (*cb).into()
                );
            }
        }
        (Ty::Enum { values: va }, Ty::Enum { values: vb }) => {
            let removed: Vec<&String> = va.iter().filter(|x| !vb.contains(x)).collect();
            let added: Vec<&String> = vb.iter().filter(|x| !va.contains(x)).collect();
            if !removed.is_empty() {
                push!("enum_values_removed", Impact::Narrowing, j(&removed), j(vb));
            }
            if !added.is_empty() {
                push!("enum_values_added", Impact::Widening, j(va), j(&added));
            }
        }
        (
            Ty::Decimal {
                scale: sa,
                precision: pa,
                min: mina,
                max: maxa,
                ..
            },
            Ty::Decimal {
                scale: sb,
                precision: pb,
                min: minb,
                max: maxb,
                ..
            },
        ) => {
            if sa != sb {
                push!(
                    "decimal_scale_changed",
                    Impact::Breaking,
                    (*sa).into(),
                    (*sb).into()
                );
            }
            if pa != pb {
                push!(
                    "decimal_precision_changed",
                    if pb > pa {
                        Impact::Widening
                    } else {
                        Impact::Narrowing
                    },
                    (*pa).into(),
                    (*pb).into()
                );
            }
            if mina != minb || maxa != maxb {
                let widen = matches!(dec_cmp(minb, mina), Some(std::cmp::Ordering::Less))
                    || (mina.is_some() && minb.is_none())
                    || matches!(dec_cmp(maxb, maxa), Some(std::cmp::Ordering::Greater))
                    || (maxa.is_some() && maxb.is_none());
                push!(
                    "range_changed",
                    if widen {
                        Impact::Widening
                    } else {
                        Impact::Narrowing
                    },
                    j(&(mina, maxa)),
                    j(&(minb, maxb))
                );
            }
        }
        (
            Ty::Int {
                min: mina,
                max: maxa,
            },
            Ty::Int {
                min: minb,
                max: maxb,
            },
        ) => {
            if mina != minb || maxa != maxb {
                let lo = |x: &Option<i64>| x.unwrap_or(i64::MIN);
                let hi = |x: &Option<i64>| x.unwrap_or(i64::MAX);
                let widen = lo(minb) < lo(mina) || hi(maxb) > hi(maxa);
                push!(
                    "range_changed",
                    if widen {
                        Impact::Widening
                    } else {
                        Impact::Narrowing
                    },
                    j(&(mina, maxa)),
                    j(&(minb, maxb))
                );
            }
        }
        (
            Ty::String {
                max_len: la,
                pattern: pa,
                ..
            },
            Ty::String {
                max_len: lb,
                pattern: pb,
                ..
            },
        ) => {
            if la != lb {
                let widen = lb.unwrap_or(u32::MAX) > la.unwrap_or(u32::MAX);
                push!(
                    "length_changed",
                    if widen {
                        Impact::Widening
                    } else {
                        Impact::Narrowing
                    },
                    j(la),
                    j(lb)
                );
            }
            if pa != pb {
                push!("pattern_changed", Impact::Breaking, j(pa), j(pb));
            }
        }
        (
            Ty::Vector {
                item: ia,
                min_len: na,
                max_len: xa,
                unique: ua,
            },
            Ty::Vector {
                item: ib,
                min_len: nb,
                max_len: xb,
                unique: ub,
            },
        ) => {
            if na != nb || xa != xb || ua != ub {
                let widen =
                    nb < na || xb.unwrap_or(u32::MAX) > xa.unwrap_or(u32::MAX) || (*ua && !*ub);
                push!(
                    "cardinality_changed",
                    if widen {
                        Impact::Widening
                    } else {
                        Impact::Narrowing
                    },
                    j(&(na, xa, ua)),
                    j(&(nb, xb, ub))
                );
            }
            diff_ty(entity, &format!("{path}[]"), ia, ib, out);
        }
        (x, y) if x == y => {}
        (x, y) if std::mem::discriminant(x) == std::mem::discriminant(y) => {
            push!("type_details_changed", Impact::Breaking, j(x), j(y))
        }
        (x, y) => push!("type_changed", Impact::Breaking, j(x), j(y)),
    }
}

/// Compare two revisions of a schema (all entities present in either).
pub fn diff(before: &SchemaIr, after: &SchemaIr) -> SchemaDiff {
    let mut changes = vec![];
    let mut names: Vec<&String> = before
        .entities
        .keys()
        .chain(after.entities.keys())
        .collect();
    names.sort();
    names.dedup();
    for n in names {
        match (
            before.resolve_entity(Some(n)).ok(),
            after.resolve_entity(Some(n)).ok(),
        ) {
            (Some(a), Some(b)) => diff_ty(n, "", &a, &b, &mut changes),
            (Some(a), None) => changes.push(Change {
                entity: n.clone(),
                path: String::new(),
                kind: "entity_removed".into(),
                impact: Impact::Breaking,
                before: j(&a),
                after: serde_json::Value::Null,
            }),
            (None, Some(b)) => changes.push(Change {
                entity: n.clone(),
                path: String::new(),
                kind: "entity_added".into(),
                impact: Impact::Neutral,
                before: serde_json::Value::Null,
                after: j(&b),
            }),
            _ => {}
        }
    }
    SchemaDiff {
        before_digest: before.digest(),
        after_digest: after.digest(),
        changes,
    }
}
