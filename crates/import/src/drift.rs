//! Semantic schema diff (CL-FR-26): required/nullable, enum values, ranges, decimal scale and
//! fraction digits, cardinality, string length and format, added/removed fields, type changes,
//! the root entity and the retained unmodeled constraints. A change that widens some values and
//! narrows others is breaking. Each change carries an
//! impact class; nothing is auto-approved, the caller re-verifies affected obligations.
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

/// Entity label of changes that concern the whole schema (root, unmodeled constraints).
pub const SCHEMA_WIDE: &str = "(schema)";

fn j<T: Serialize>(v: &T) -> serde_json::Value {
    serde_json::to_value(v).unwrap_or_default()
}

fn dec_cmp(a: &Option<String>, b: &Option<String>) -> Option<std::cmp::Ordering> {
    crate::dec_cmp(a.as_deref()?, b.as_deref()?)
}

/// Impact of a change that may widen some values and narrow others: a change that does both is
/// breaking in either role (as a source it adds values, as a target it removes accepted ones).
fn bounds_impact(widen: bool, narrow: bool) -> Impact {
    match (widen, narrow) {
        (true, true) => Impact::Breaking,
        (true, false) => Impact::Widening,
        (false, true) => Impact::Narrowing,
        // Same effective bounds written differently.
        (false, false) => Impact::Neutral,
    }
}

/// (widens, narrows) for one decimal bound; `lower` selects the direction. An absent bound is
/// unbounded; an unparseable or incomparable pair is treated as both.
fn dec_bound(a: &Option<String>, b: &Option<String>, lower: bool) -> (bool, bool) {
    use std::cmp::Ordering::*;
    match (a, b) {
        (None, None) => (false, false),
        (Some(_), None) => (true, false),
        (None, Some(_)) => (false, true),
        (Some(_), Some(_)) => match dec_cmp(b, a) {
            Some(Equal) => (false, false),
            Some(Less) => (lower, !lower),
            Some(Greater) => (!lower, lower),
            None => (true, true),
        },
    }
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
                max_fraction_digits: fda,
            },
            Ty::Decimal {
                scale: sb,
                precision: pb,
                min: minb,
                max: maxb,
                max_fraction_digits: fdb,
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
                let (wl, nl) = dec_bound(mina, minb, true);
                let (wh, nh) = dec_bound(maxa, maxb, false);
                if wl || nl || wh || nh {
                    push!(
                        "range_changed",
                        bounds_impact(wl || wh, nl || nh),
                        j(&(mina, maxa)),
                        j(&(minb, maxb))
                    );
                }
            }
            // Effective fraction digits: absent means the full scale.
            let fa = fda.unwrap_or(*sa).min(*sa);
            let fb = fdb.unwrap_or(*sb).min(*sb);
            if sa == sb && fa != fb {
                push!(
                    "fraction_digits_changed",
                    if fb > fa {
                        Impact::Widening
                    } else {
                        Impact::Narrowing
                    },
                    j(fda),
                    j(fdb)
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
                let narrow = lo(minb) > lo(mina) || hi(maxb) < hi(maxa);
                push!(
                    "range_changed",
                    bounds_impact(widen, narrow),
                    j(&(mina, maxa)),
                    j(&(minb, maxb))
                );
            }
        }
        (
            Ty::String {
                min_len: na,
                max_len: la,
                pattern: pa,
                format: fa,
                charset: ca,
            },
            Ty::String {
                min_len: nb,
                max_len: lb,
                pattern: pb,
                format: fb,
                charset: cb,
            },
        ) => {
            if la != lb || na != nb {
                let (xa, xb) = (la.unwrap_or(u32::MAX), lb.unwrap_or(u32::MAX));
                push!(
                    "length_changed",
                    bounds_impact(nb < na || xb > xa, nb > na || xb < xa),
                    j(&(na, la)),
                    j(&(nb, lb))
                );
            }
            if pa != pb {
                push!("pattern_changed", Impact::Breaking, j(pa), j(pb));
            }
            if ca != cb {
                push!("charset_changed", Impact::Breaking, j(ca), j(cb));
            }
            if fa != fb {
                push!(
                    "format_changed",
                    match (fa, fb) {
                        (Some(_), None) => Impact::Widening,
                        (None, Some(_)) => Impact::Narrowing,
                        _ => Impact::Breaking,
                    },
                    j(fa),
                    j(fb)
                );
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
                let (ma, mb) = (xa.unwrap_or(u32::MAX), xb.unwrap_or(u32::MAX));
                let widen = nb < na || mb > ma || (*ua && !*ub);
                let narrow = nb > na || mb < ma || (!*ua && *ub);
                push!(
                    "cardinality_changed",
                    bounds_impact(widen, narrow),
                    j(&(na, xa, ua)),
                    j(&(nb, xb, ub))
                );
            }
            diff_ty(entity, &format!("{path}[]"), ia, ib, out);
        }
        // Changes inside a case are reported at the path of the union: mappings read case
        // fields through the union value.
        (
            Ty::TaggedUnion {
                discriminator: da,
                cases: ca,
            },
            Ty::TaggedUnion {
                discriminator: db,
                cases: cb,
            },
        ) if da == db => {
            let tags = |c: &[contractlens_core::schema::UnionCase]| -> Vec<String> {
                c.iter().map(|c| c.tag.clone()).collect()
            };
            let (ta, tb) = (tags(ca), tags(cb));
            let removed: Vec<&String> = ta.iter().filter(|x| !tb.contains(x)).collect();
            let added: Vec<&String> = tb.iter().filter(|x| !ta.contains(x)).collect();
            if !removed.is_empty() {
                push!(
                    "union_cases_removed",
                    Impact::Narrowing,
                    j(&removed),
                    j(&tb)
                );
            }
            if !added.is_empty() {
                push!("union_cases_added", Impact::Widening, j(&ta), j(&added));
            }
            for x in ca {
                if let Some(y) = cb.iter().find(|y| y.tag == x.tag) {
                    let mut inner = vec![];
                    diff_ty(entity, "", &x.ty, &y.ty, &mut inner);
                    out.extend(inner.into_iter().map(|c| Change {
                        path: path.to_string(),
                        before: serde_json::json!({"case": x.tag, "path": c.path, "value": c.before}),
                        after: serde_json::json!({"case": x.tag, "path": c.path, "value": c.after}),
                        ..c
                    }));
                }
            }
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
    if before.root != after.root {
        changes.push(Change {
            entity: SCHEMA_WIDE.into(),
            path: String::new(),
            kind: "root_changed".into(),
            impact: Impact::Breaking,
            before: j(&before.root),
            after: j(&after.root),
        });
    }
    diff_unsupported(before, after, &mut changes);
    SchemaDiff {
        before_digest: before.digest(),
        after_digest: after.digest(),
        changes,
    }
}

/// Unmodeled constraints are compared by location and keyword. Their meaning is unknown to the
/// IR, so any change is breaking and attributed to the whole schema (empty path).
fn diff_unsupported(before: &SchemaIr, after: &SchemaIr, out: &mut Vec<Change>) {
    use contractlens_core::schema::OpaqueConstraint;
    let key = |u: &OpaqueConstraint| (u.path.clone(), u.keyword.clone());
    let group = |s: &SchemaIr| {
        let mut m: std::collections::BTreeMap<(String, String), Vec<serde_json::Value>> =
            std::collections::BTreeMap::new();
        for u in &s.unsupported {
            m.entry(key(u)).or_default().push(u.value.clone());
        }
        m
    };
    let (ga, gb) = (group(before), group(after));
    let mut keys: Vec<&(String, String)> = ga.keys().chain(gb.keys()).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        let (va, vb) = (ga.get(k), gb.get(k));
        if va == vb {
            continue;
        }
        let kind = match (va, vb) {
            (Some(_), None) => "unsupported_removed",
            (None, Some(_)) => "unsupported_added",
            _ => "unsupported_changed",
        };
        let show = |v: Option<&Vec<serde_json::Value>>| match v {
            Some(v) => serde_json::json!({"path": k.0, "keyword": k.1, "values": v}),
            None => serde_json::Value::Null,
        };
        out.push(Change {
            entity: SCHEMA_WIDE.into(),
            path: String::new(),
            kind: kind.into(),
            impact: Impact::Breaking,
            before: show(va),
            after: show(vb),
        });
    }
}
