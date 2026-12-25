//! Type checker: DSL AST + schemas -> canonical transform IR (CL-FR-12).
//! Totality/exhaustiveness for enums, explicit conversions only, unknown paths rejected,
//! required outputs must be assigned. Conditions that can only be decided per input
//! (range narrowing, absent operands) are reported as warnings and become proof
//! obligations (totality / target validity) instead of being silently accepted.
use crate::decimal::{fmt_decimal, parse_decimal, rescale_exact};
use crate::diag::{Diagnostic, Severity, has_errors};
use crate::dsl::{ComplementMode, DomainRule, Expr, MappingSpec, Mode, ROOT_KEY};
use crate::ir::{ComplementIr, Node, Op, Output, PreserveIr, TransformIr};
use crate::schema::{Field, SchemaIr, Ty, UnionCase};
use crate::value::path_of;
use std::collections::{BTreeMap, BTreeSet};

/// Upper bound on `split` parts (keeps the result a small bounded vector).
pub const MAX_SPLIT_PARTS: u32 = 1024;
/// Upper bound on the declared matches per left item of a `join`.
pub const MAX_JOIN_MATCHES: u32 = 1024;

pub fn dec_ty(scale: u32) -> Ty {
    Ty::Decimal {
        precision: 18,
        scale,
        min: None,
        max: None,
        max_fraction_digits: None,
    }
}

pub struct Checker<'a> {
    pub input: &'a Ty,
    pub complement: Option<&'a Ty>,
    /// Iteration scopes (`vmap`/`filter`/`fold` items and `fold` accumulators), innermost
    /// last; mirrors the runtime `Env::items` stack. `true` marks an accumulator.
    scopes: Vec<(Ty, bool)>,
    /// Unit tags of the iteration scopes during the unit check, mirroring `scopes`; `true`
    /// marks a scope whose items are source data with traceable nested annotations.
    unit_scopes: Vec<(UnitTag, bool)>,
    pub diags: Vec<Diagnostic>,
}

fn n(op: Op, ty: Ty, mm: bool, mn: bool, at: &str, args: Vec<Node>) -> Node {
    Node {
        op,
        ty,
        may_missing: mm,
        may_null: mn,
        at: at.to_string(),
        args,
    }
}

/// The value type of a vector item type and whether the item may be null.
fn peel(t: &Ty) -> (Ty, bool) {
    match t {
        Ty::Nullable { of } => (peel(of).0, true),
        t => (t.clone(), false),
    }
}

/// Least common type of two branch types.
pub fn unify(a: &Ty, b: &Ty) -> Option<Ty> {
    use Ty::*;
    Some(match (a, b) {
        (Null, x) | (x, Null) => x.clone(),
        (Bool, Bool) => Bool,
        (Int { .. }, Int { .. }) => Ty::int(),
        (Int { .. }, Decimal { scale, .. }) | (Decimal { scale, .. }, Int { .. }) => dec_ty(*scale),
        (Decimal { scale: s1, .. }, Decimal { scale: s2, .. }) => dec_ty((*s1).max(*s2)),
        (Enum { values: v1 }, Enum { values: v2 }) => {
            let s: BTreeSet<std::string::String> = v1.iter().chain(v2.iter()).cloned().collect();
            Enum {
                values: s.into_iter().collect(),
            }
        }
        (Timestamp { .. }, Timestamp { .. }) => {
            // The wider of the two profiles when one contains the other, else the default.
            if a.timestamp_within(b) {
                b.clone()
            } else if b.timestamp_within(a) {
                a.clone()
            } else {
                Ty::timestamp()
            }
        }
        (Nullable { of: x }, Nullable { of: y }) => Nullable {
            of: Box::new(unify(x, y)?),
        },
        (Nullable { of: x }, y) | (y, Nullable { of: x }) => Nullable {
            of: Box::new(unify(x, y)?),
        },
        (Date, Date) => Date,
        (Identifier { namespace: n1, .. }, Identifier { namespace: n2, .. }) if n1 == n2 => {
            Identifier {
                namespace: n1.clone(),
                max_len: None,
                pattern: None,
            }
        }
        (x, y) if x.is_stringy() && y.is_stringy() => Ty::string(),
        (Record { fields: f1, .. }, Record { fields: f2, .. }) => {
            if f1.len() != f2.len() {
                return None;
            }
            let mut fs = vec![];
            for (x, y) in f1.iter().zip(f2.iter()) {
                if x.name != y.name {
                    return None;
                }
                fs.push(Field::new(
                    &x.name,
                    unify(&x.ty, &y.ty)?,
                    x.required && y.required,
                    x.nullable || y.nullable,
                ));
            }
            Record {
                fields: fs,
                closed: true,
            }
        }
        (
            Vector {
                item: i1,
                min_len: a1,
                max_len: b1,
                ..
            },
            Vector {
                item: i2,
                min_len: a2,
                max_len: b2,
                ..
            },
        ) => Vector {
            item: Box::new(unify(i1, i2)?),
            min_len: (*a1).min(*a2),
            max_len: match (b1, b2) {
                (Some(x), Some(y)) => Some((*x).max(*y)),
                _ => None,
            },
            unique: false,
        },
        (
            TaggedUnion {
                discriminator: d1,
                cases: c1,
            },
            TaggedUnion {
                discriminator: d2,
                cases: c2,
            },
        ) if d1 == d2 => {
            let mut cases: BTreeMap<std::string::String, Ty> =
                c1.iter().map(|c| (c.tag.clone(), c.ty.clone())).collect();
            for c in c2 {
                let t = match cases.get(&c.tag) {
                    Some(t) => unify(t, &c.ty)?,
                    None => c.ty.clone(),
                };
                cases.insert(c.tag.clone(), t);
            }
            TaggedUnion {
                discriminator: d1.clone(),
                cases: cases
                    .into_iter()
                    .map(|(tag, ty)| UnionCase { tag, ty })
                    .collect(),
            }
        }
        _ => return None,
    })
}

/// Static assignability of a value type into a declared type.
pub fn assignable(src: &Ty, tgt: &Ty) -> Result<(), String> {
    use Ty::*;
    match (src, tgt) {
        (_, Opaque { .. }) => Ok(()),
        (Null, _) => Ok(()),
        (Bool, Bool) | (Int { .. }, Int { .. }) | (Int { .. }, Decimal { .. }) | (Date, Date) => Ok(()),
        (Timestamp { .. }, Timestamp { .. }) => {
            if src.timestamp_within(tgt) {
                Ok(())
            } else {
                Err("the timestamp profile (fraction digits, offset policy) is wider than the target's; there is no implicit narrowing".into())
            }
        }
        (Decimal { scale: s, .. }, Decimal { scale: t, .. }) => {
            if s <= t {
                Ok(())
            } else {
                Err(format!("decimal scale {s} does not fit target scale {t}; use rescale/scale_ratio with explicit rounding"))
            }
        }
        (Decimal { .. }, Int { .. }) => {
            Err("decimal to integer needs an explicit conversion (exact_minor_units, rescale or cast_exact)".into())
        }
        (Enum { values: v }, Enum { values: t }) => {
            let extra: Vec<&std::string::String> = v.iter().filter(|x| !t.contains(x)).collect();
            if extra.is_empty() {
                Ok(())
            } else {
                Err(format!("values {extra:?} are not accepted by the target enum {t:?}"))
            }
        }
        (Enum { .. } | String { .. } | Identifier { .. } | Timestamp { .. } | Date, String { .. }) => Ok(()),
        (Identifier { namespace: a, .. }, Identifier { namespace: b, .. })
            if !a.is_empty() && !b.is_empty() && a != b =>
        {
            Err(format!(
                "identifier namespace '{a}' is not namespace '{b}'; an explicit cast_exact (reviewed identity relation) is required"
            ))
        }
        (Identifier { .. } | Enum { .. }, Identifier { .. }) => Ok(()),
        (String { .. }, Identifier { .. } | Enum { .. } | Timestamp { .. } | Date) => {
            Err("implicit string narrowing is not allowed; use cast_exact".into())
        }
        (Record { fields: sf, .. }, Record { fields: tf, closed }) => {
            for f in tf {
                match sf.iter().find(|x| x.name == f.name) {
                    Some(x) => assignable(&x.ty, &f.ty).map_err(|e| format!("{}: {e}", f.name))?,
                    None => {
                        if f.required {
                            return Err(format!("required field '{}' not produced", f.name));
                        }
                    }
                }
            }
            if *closed
                && let Some(x) = sf.iter().find(|x| !tf.iter().any(|f| f.name == x.name)) {
                    return Err(format!("field '{}' not accepted by closed target record", x.name));
                }
            Ok(())
        }
        (Vector { item: a, .. }, Vector { item: b, .. }) => assignable(a, b),
        (Nullable { of: a }, Nullable { of: b }) => assignable(a, b),
        (a, Nullable { of: b }) => assignable(a, b),
        (Nullable { .. }, _) => Err(
            "items may be null but the target does not accept null items; handle them explicitly (vmap with coalesce on_null)"
                .into(),
        ),
        (
            TaggedUnion {
                discriminator: ds,
                cases: cs,
            },
            TaggedUnion {
                discriminator: dt,
                cases: ct,
            },
        ) => {
            if ds != dt {
                return Err(format!(
                    "union discriminator '{ds}' is not the target's '{dt}'; rebuild the value with match_tag and tagged"
                ));
            }
            for c in cs {
                match ct.iter().find(|x| x.tag == c.tag) {
                    Some(x) => assignable(&c.ty, &x.ty).map_err(|e| format!("<{}> {e}", c.tag))?,
                    None => {
                        return Err(format!(
                            "union case '{}' is not accepted by the target union",
                            c.tag
                        ));
                    }
                }
            }
            Ok(())
        }
        (Record { .. }, TaggedUnion { .. }) => {
            Err("a record is not a tagged union; construct the case with tagged".into())
        }
        (s, t) => Err(format!("{} cannot be assigned to {}", s.kind_name(), t.kind_name())),
    }
}

impl<'a> Checker<'a> {
    pub fn new(input: &'a Ty, complement: Option<&'a Ty>) -> Self {
        Checker {
            input,
            complement,
            scopes: vec![],
            unit_scopes: vec![],
            diags: vec![],
        }
    }
    fn err(&mut self, code: &str, at: &str, msg: impl Into<String>) -> Option<Node> {
        self.diags.push(Diagnostic::error(code, at, msg));
        None
    }
    fn warn(&mut self, code: &str, at: &str, msg: impl Into<String>) {
        self.diags.push(Diagnostic::warning(code, at, msg));
    }

    fn walk_path(&mut self, root: &Ty, path: &[String], at: &str) -> Option<(Ty, bool, bool)> {
        // Walk by reference: cloning the record here made a mapping that reads every field of a
        // wide schema quadratic in its size (CL-NFR-07).
        let mut cur = root;
        let mut tag_enum;
        let (mut mm, mut mn) = (false, false);
        for p in path {
            // The discriminator of a tagged union is readable; case fields need `match_tag`.
            if let Ty::TaggedUnion {
                discriminator,
                cases,
            } = cur
            {
                if p != discriminator {
                    self.err(
                        "TYPE_UNION_FIELD",
                        at,
                        format!(
                            "'{p}' is not the discriminator '{discriminator}' of the tagged union; read case fields inside match_tag"
                        ),
                    );
                    return None;
                }
                tag_enum = Ty::Enum {
                    values: cases.iter().map(|c| c.tag.clone()).collect(),
                };
                cur = &tag_enum;
                continue;
            }
            let Ty::Record { fields, .. } = cur else {
                self.err(
                    "TYPE_NOT_RECORD",
                    at,
                    format!("cannot select '{p}' from {}", cur.kind_name()),
                );
                return None;
            };
            match fields.iter().find(|f| &f.name == p) {
                Some(f) => {
                    mm |= !f.required;
                    mn |= f.nullable;
                    cur = &f.ty;
                }
                None => {
                    self.err(
                        "TYPE_UNKNOWN_FIELD",
                        at,
                        format!("unknown field '{}'", path.join(".")),
                    );
                    return None;
                }
            }
        }
        Some((cur.clone(), mm, mn))
    }

    fn absent_warn(&mut self, a: &Node, op: &str, at: &str) {
        if a.may_missing || a.may_null {
            self.warn(
                "TYPE_OPERAND_MAY_BE_ABSENT",
                at,
                format!("operand of {op} may be missing/null; evaluation then fails (checked by the totality obligation)"),
            );
        }
    }

    pub fn check(&mut self, e: &Expr, at: &str) -> Option<Node> {
        use Expr as E;
        let kids: Vec<(String, &Expr)> = e.children();
        let sub = |s: &mut Self, i: usize| -> Option<Node> {
            let (k, c) = &kids[i];
            s.check(c, &format!("{at}{k}"))
        };
        match e {
            E::Field { path } => {
                let p = path_of(path);
                if p.is_empty() {
                    return self.err("TYPE_EMPTY_PATH", at, "empty path");
                }
                let root = self.input;
                let (t, mm, mn) = self.walk_path(root, &p, at)?;
                if let Ty::Opaque { reason } = &t {
                    let m = format!(
                        "field has an unsupported type and cannot be used in a mapping: {reason}"
                    );
                    return self.err("TYPE_OPAQUE", at, m);
                }
                Some(n(Op::Field { path: p }, t, mm, mn, at, vec![]))
            }
            E::Complement { path } => {
                let Some(c) = self.complement else {
                    return self.err(
                        "DSL_COMPLEMENT_CONTEXT",
                        at,
                        "complement(...) is only valid in a lens inverse",
                    );
                };
                let p = path_of(path);
                let (t, mm, mn) = self.walk_path(c, &p, at)?;
                Some(n(Op::Complement { path: p }, t, mm, mn, at, vec![]))
            }
            E::Item | E::Acc => {
                let want_acc = matches!(e, E::Acc);
                match self.scopes.iter().rposition(|(_, a)| *a == want_acc) {
                    Some(i) => {
                        let depth = i as u32;
                        let op = if want_acc {
                            Op::Acc { depth }
                        } else {
                            Op::Item { depth }
                        };
                        let (t, mn) = peel(&self.scopes[i].0);
                        Some(n(op, t, false, mn, at, vec![]))
                    }
                    None if want_acc => self.err(
                        "DSL_ACC_CONTEXT",
                        at,
                        "acc is only valid inside a fold body",
                    ),
                    None => self.err(
                        "DSL_ITEM_CONTEXT",
                        at,
                        "item is only valid inside a vmap/filter/fold/match_tag body",
                    ),
                }
            }
            E::Get { path, .. } => {
                let v = sub(self, 0)?;
                let p = path_of(path);
                let (t, mm, mn) = self.walk_path(&v.ty.clone(), &p, at)?;
                let (vm, vn) = (v.may_missing, v.may_null);
                Some(n(Op::Get { path: p }, t, mm || vm, mn || vn, at, vec![v]))
            }
            E::Lit { value, ty } => self.check_lit(value, ty.as_deref(), at),
            E::Record { fields } => {
                let mut args = vec![];
                let mut fs = vec![];
                for (i, k) in fields.keys().enumerate() {
                    let c = sub(self, i)?;
                    fs.push(Field::new(k, c.ty.clone(), !c.may_missing, c.may_null));
                    args.push(c);
                }
                Some(n(
                    Op::Record {
                        names: fields.keys().cloned().collect(),
                    },
                    Ty::Record {
                        fields: fs,
                        closed: true,
                    },
                    false,
                    false,
                    at,
                    args,
                ))
            }
            E::Vector { items } => {
                let mut args = vec![];
                let mut t: Option<Ty> = None;
                for i in 0..items.len() {
                    let c = sub(self, i)?;
                    if c.may_missing || c.may_null {
                        self.warn(
                            "TYPE_OPERAND_MAY_BE_ABSENT",
                            at,
                            "vector items may not be missing/null; evaluation fails otherwise",
                        );
                    }
                    t = Some(match t {
                        None => c.ty.clone(),
                        Some(p) => match unify(&p, &c.ty) {
                            Some(u) => u,
                            None => {
                                return self.err(
                                    "TYPE_MISMATCH",
                                    at,
                                    "vector items have incompatible types",
                                );
                            }
                        },
                    });
                    args.push(c);
                }
                let k = items.len() as u32;
                let ty = Ty::Vector {
                    item: Box::new(t.unwrap_or(Ty::Null)),
                    min_len: k,
                    max_len: Some(k),
                    unique: false,
                };
                Some(n(Op::Vector, ty, false, false, at, args))
            }
            E::MapEnum { cases, default, .. } => {
                let v = sub(self, 0)?;
                match &v.ty {
                    Ty::Enum { values } => {
                        for k in cases.keys() {
                            if !values.contains(k) {
                                return self.err(
                                    "DSL_ENUM_CASE_UNKNOWN",
                                    at,
                                    format!(
                                        "case '{k}' is not a value of the source enum {values:?}"
                                    ),
                                );
                            }
                        }
                        let uncovered: Vec<&String> =
                            values.iter().filter(|x| !cases.contains_key(*x)).collect();
                        if !uncovered.is_empty() && default.is_none() {
                            return self.err(
                                "TYPE_NON_EXHAUSTIVE",
                                at,
                                format!("map_enum does not cover {uncovered:?} and has no default"),
                            );
                        }
                        if uncovered.is_empty() && default.is_some() {
                            self.warn(
                                "DSL_UNREACHABLE_DEFAULT",
                                at,
                                "default is unreachable: all values are covered",
                            );
                        }
                    }
                    t if t.is_stringy() => {
                        if default.is_none() {
                            return self.err(
                                "TYPE_NON_EXHAUSTIVE",
                                at,
                                "map_enum over a free string requires a default",
                            );
                        }
                    }
                    t => {
                        let k = t.kind_name();
                        return self.err(
                            "TYPE_MISMATCH",
                            at,
                            format!("map_enum expects an enum, got {k}"),
                        );
                    }
                }
                let mut outs: BTreeSet<String> = cases.values().cloned().collect();
                if let Some(d) = default {
                    outs.insert(d.clone());
                }
                let (mm, mn) = (v.may_missing, v.may_null);
                Some(n(
                    Op::MapEnum {
                        cases: cases.iter().map(|(a, b)| (a.clone(), b.clone())).collect(),
                        default: default.clone(),
                    },
                    Ty::Enum {
                        values: outs.into_iter().collect(),
                    },
                    mm,
                    mn,
                    at,
                    vec![v],
                ))
            }
            E::If { .. } => {
                let c = sub(self, 0)?;
                let t = sub(self, 1)?;
                let o = sub(self, 2)?;
                if c.ty != Ty::Bool {
                    return self.err("TYPE_MISMATCH", at, "if condition must be boolean");
                }
                self.absent_warn(&c, "if", at);
                let Some(u) = unify(&t.ty, &o.ty) else {
                    let m = format!(
                        "branches have incompatible types {} and {}",
                        t.ty.kind_name(),
                        o.ty.kind_name()
                    );
                    return self.err("TYPE_MISMATCH", at, m);
                };
                let mm = t.may_missing || o.may_missing;
                let mn = t.may_null || o.may_null;
                Some(n(Op::If, u, mm, mn, at, vec![c, t, o]))
            }
            E::Eq { .. } | E::Ne { .. } => {
                let a = sub(self, 0)?;
                let b = sub(self, 1)?;
                let ok = (a.ty.is_numeric() && b.ty.is_numeric())
                    || (a.ty.is_stringy() && b.ty.is_stringy())
                    || (a.ty == Ty::Bool && b.ty == Ty::Bool)
                    || a.ty == Ty::Null
                    || b.ty == Ty::Null;
                if !ok {
                    let m = format!(
                        "cannot compare {} with {}",
                        a.ty.kind_name(),
                        b.ty.kind_name()
                    );
                    return self.err("TYPE_MISMATCH", at, m);
                }
                let op = if matches!(e, E::Eq { .. }) {
                    Op::Eq
                } else {
                    Op::Ne
                };
                Some(n(op, Ty::Bool, false, false, at, vec![a, b]))
            }
            E::Lt { .. } | E::Le { .. } | E::Gt { .. } | E::Ge { .. } => {
                let a = sub(self, 0)?;
                let b = sub(self, 1)?;
                if !a.ty.is_numeric() || !b.ty.is_numeric() {
                    return self.err("TYPE_MISMATCH", at, "ordering comparison requires numbers");
                }
                self.absent_warn(&a, "comparison", at);
                self.absent_warn(&b, "comparison", at);
                let op = match e {
                    E::Lt { .. } => Op::Lt,
                    E::Le { .. } => Op::Le,
                    E::Gt { .. } => Op::Gt,
                    _ => Op::Ge,
                };
                Some(n(op, Ty::Bool, false, false, at, vec![a, b]))
            }
            E::And { args } | E::Or { args } => {
                let mut v = vec![];
                for i in 0..args.len() {
                    let c = sub(self, i)?;
                    if c.ty != Ty::Bool {
                        return self.err("TYPE_MISMATCH", at, "boolean operands required");
                    }
                    self.absent_warn(&c, "and/or", at);
                    v.push(c);
                }
                if v.is_empty() {
                    return self.err("DSL_ARITY", at, "and/or need at least one argument");
                }
                let op = if matches!(e, E::And { .. }) {
                    Op::And
                } else {
                    Op::Or
                };
                Some(n(op, Ty::Bool, false, false, at, v))
            }
            E::Not { .. } => {
                let c = sub(self, 0)?;
                if c.ty != Ty::Bool {
                    return self.err("TYPE_MISMATCH", at, "not expects boolean");
                }
                self.absent_warn(&c, "not", at);
                Some(n(Op::Not, Ty::Bool, false, false, at, vec![c]))
            }
            E::IsMissing { .. } | E::IsNull { .. } | E::IsPresent { .. } => {
                let c = sub(self, 0)?;
                let op = match e {
                    E::IsMissing { .. } => Op::IsMissing,
                    E::IsNull { .. } => Op::IsNull,
                    _ => Op::IsPresent,
                };
                Some(n(op, Ty::Bool, false, false, at, vec![c]))
            }
            E::Coalesce {
                on_missing,
                on_null,
                ..
            } => {
                let v = sub(self, 0)?;
                let mut args = vec![v.clone()];
                let mut ty = v.ty.clone();
                let mut mm = v.may_missing && on_missing.is_none();
                let mut mn = v.may_null && on_null.is_none();
                let mut idx = 1;
                for present in [on_missing.is_some(), on_null.is_some()] {
                    if present {
                        let c = sub(self, idx)?;
                        idx += 1;
                        ty = match unify(&ty, &c.ty) {
                            Some(u) => u,
                            None => {
                                return self.err(
                                    "TYPE_MISMATCH",
                                    at,
                                    "coalesce alternatives have incompatible types",
                                );
                            }
                        };
                        mm |= c.may_missing;
                        mn |= c.may_null;
                        args.push(c);
                    }
                }
                if !v.may_missing && !v.may_null {
                    self.warn(
                        "DSL_REDUNDANT",
                        at,
                        "coalesce on a value that is never missing or null",
                    );
                }
                let op = Op::Coalesce {
                    has_missing: on_missing.is_some(),
                    has_null: on_null.is_some(),
                };
                Some(n(op, ty, mm, mn, at, args))
            }
            E::Add { .. } | E::Sub { .. } | E::Mul { .. } => {
                let a = sub(self, 0)?;
                let b = sub(self, 1)?;
                let (Some(sa), Some(sb)) = (a.ty.scale(), b.ty.scale()) else {
                    return self.err("TYPE_MISMATCH", at, "arithmetic requires numbers");
                };
                self.absent_warn(&a, "arithmetic", at);
                self.absent_warn(&b, "arithmetic", at);
                let both_int = matches!(a.ty, Ty::Int { .. }) && matches!(b.ty, Ty::Int { .. });
                let (op, sc) = match e {
                    E::Add { .. } => (Op::Add, sa.max(sb)),
                    E::Sub { .. } => (Op::Sub, sa.max(sb)),
                    _ => (Op::Mul, sa + sb),
                };
                if sc > crate::decimal::MAX_SCALE {
                    return self.err("TYPE_SCALE", at, "result scale exceeds 18");
                }
                let t = if both_int { Ty::int() } else { dec_ty(sc) };
                Some(n(op, t, false, false, at, vec![a, b]))
            }
            E::Neg { .. } => {
                let a = sub(self, 0)?;
                if !a.ty.is_numeric() {
                    return self.err("TYPE_MISMATCH", at, "neg requires a number");
                }
                let t = if matches!(a.ty, Ty::Int { .. }) {
                    Ty::int()
                } else {
                    dec_ty(a.ty.scale().unwrap_or(0))
                };
                let (mm, mn) = (a.may_missing, a.may_null);
                Some(n(Op::Neg, t, mm, mn, at, vec![a]))
            }
            E::ExactMinorUnits { scale, .. }
            | E::FromMinorUnits { scale, .. }
            | E::Rescale { scale, .. }
            | E::ScaleRatio { scale, .. } => {
                let a = sub(self, 0)?;
                if *scale > crate::decimal::MAX_SCALE {
                    return self.err("TYPE_SCALE", at, "scale exceeds 18");
                }
                if !a.ty.is_numeric() {
                    let m = format!(
                        "{} requires a number, got {}",
                        e.op_name(),
                        a.ty.kind_name()
                    );
                    return self.err("TYPE_MISMATCH", at, m);
                }
                let (op, t) = match e {
                    E::ExactMinorUnits { scale, .. } => {
                        (Op::ExactMinorUnits { scale: *scale }, Ty::int())
                    }
                    E::FromMinorUnits { scale, .. } => {
                        if !matches!(a.ty, Ty::Int { .. }) {
                            return self.err(
                                "TYPE_MISMATCH",
                                at,
                                "from_minor_units requires an integer",
                            );
                        }
                        (Op::FromMinorUnits { scale: *scale }, dec_ty(*scale))
                    }
                    E::Rescale {
                        scale, rounding, ..
                    } => (
                        Op::Rescale {
                            scale: *scale,
                            rounding: *rounding,
                        },
                        dec_ty(*scale),
                    ),
                    E::ScaleRatio {
                        numer,
                        denom,
                        scale,
                        rounding,
                        ..
                    } => {
                        if *denom <= 0 {
                            return self.err("DSL_RATIO", at, "denom must be a positive integer");
                        }
                        let op = Op::ScaleRatio {
                            numer: *numer,
                            denom: *denom,
                            scale: *scale,
                            rounding: *rounding,
                        };
                        (op, dec_ty(*scale))
                    }
                    _ => unreachable!(),
                };
                let (mm, mn) = (a.may_missing, a.may_null);
                Some(n(op, t, mm, mn, at, vec![a]))
            }
            E::CastExact { to, .. } => {
                let a = sub(self, 0)?;
                if let Ty::Decimal { scale, .. } = to
                    && *scale > crate::decimal::MAX_SCALE
                {
                    return self.err("TYPE_SCALE", at, "scale exceeds 18");
                }
                let ok = match to {
                    Ty::Int { .. } | Ty::Decimal { .. } => a.ty.is_numeric(),
                    Ty::Enum { .. }
                    | Ty::String { .. }
                    | Ty::Identifier { .. }
                    | Ty::Timestamp { .. }
                    | Ty::Date => a.ty.is_stringy(),
                    Ty::Bool => a.ty == Ty::Bool,
                    _ => false,
                };
                if let Some((_, m)) = to.structure_errors().first() {
                    return self.err("SCHEMA_TYPE_INVALID", at, format!("cast target: {m}"));
                }
                if !ok {
                    let m = format!("cannot cast {} to {}", a.ty.kind_name(), to.kind_name());
                    return self.err("TYPE_MISMATCH", at, m);
                }
                let (mm, mn) = (a.may_missing, a.may_null);
                Some(n(
                    Op::CastExact { to: to.clone() },
                    to.clone(),
                    mm,
                    mn,
                    at,
                    vec![a],
                ))
            }
            E::Plugin {
                plugin,
                operation,
                digest,
                returns,
                ..
            } => {
                let a = sub(self, 0)?;
                if let Err((code, m)) = plugin_op_shape(plugin, operation, digest, &a.ty, returns) {
                    return self.err(code, at, m);
                }
                self.warn(
                    "PLUGIN_OP_UNPROVED",
                    at,
                    "a plugin operation is never proved: obligations that depend on it are UNKNOWN",
                );
                let op = Op::Plugin {
                    plugin: plugin.clone(),
                    operation: operation.clone(),
                    digest: digest.clone(),
                };
                let (mm, mn) = (a.may_missing, a.may_null);
                Some(n(op, returns.clone(), mm, mn, at, vec![a]))
            }
            E::Concat { parts } => {
                let mut v = vec![];
                for i in 0..parts.len() {
                    let c = sub(self, i)?;
                    if !c.ty.is_stringy() {
                        return self.err("TYPE_MISMATCH", at, "concat requires strings");
                    }
                    self.absent_warn(&c, "concat", at);
                    v.push(c);
                }
                Some(n(Op::Concat, Ty::string(), false, false, at, v))
            }
            E::ParseInt { .. }
            | E::ToString { .. }
            | E::TsDate { .. }
            | E::Len { .. }
            | E::Index { .. } => {
                let a = sub(self, 0)?;
                let (op, t) = match e {
                    E::ParseInt { .. } => {
                        if !a.ty.is_stringy() {
                            return self.err("TYPE_MISMATCH", at, "parse_int requires a string");
                        }
                        (Op::ParseInt, Ty::int())
                    }
                    E::ToString { .. } => {
                        if matches!(
                            a.ty,
                            Ty::Record { .. } | Ty::Vector { .. } | Ty::TaggedUnion { .. }
                        ) {
                            return self.err("TYPE_MISMATCH", at, "to_string requires a scalar");
                        }
                        (Op::ToString, Ty::string())
                    }
                    E::TsDate { tz, .. } => {
                        // `UTC` is the default and has one canonical form (absent).
                        let tz = match tz.as_deref() {
                            None | Some("UTC") => None,
                            Some(z) if crate::interp::parse_fixed_offset(z).is_some() => {
                                Some(z.to_string())
                            }
                            Some(z) => {
                                let m = format!(
                                    "time zone '{z}' is not UTC or a fixed offset +hh:mm/-hh:mm; named zones need a time zone database, which is not available"
                                );
                                return self.err("DSL_TIME_ZONE", at, m);
                            }
                        };
                        let ok = matches!(a.ty, Ty::Timestamp { .. })
                            || matches!(&a.ty, Ty::String { format: Some(f), .. } if f == "date-time");
                        if !ok {
                            return self.err("TYPE_MISMATCH", at, "ts_date requires a timestamp");
                        }
                        (Op::TsDate { tz }, Ty::Date)
                    }
                    E::Len { .. } => match &a.ty {
                        Ty::Vector {
                            min_len, max_len, ..
                        } => (
                            Op::Len,
                            Ty::Int {
                                min: Some(*min_len as i64),
                                max: max_len.map(|x| x as i64),
                            },
                        ),
                        _ => return self.err("TYPE_MISMATCH", at, "len requires a vector"),
                    },
                    E::Index { index, .. } => match &a.ty {
                        Ty::Vector { item, .. } => {
                            let (t, null_item) = peel(item);
                            let (mm, mn) = (a.may_missing, a.may_null || null_item);
                            return Some(n(Op::Index { index: *index }, t, mm, mn, at, vec![a]));
                        }
                        _ => return self.err("TYPE_MISMATCH", at, "index requires a vector"),
                    },
                    _ => unreachable!(),
                };
                let (mm, mn) = (a.may_missing, a.may_null);
                Some(n(op, t, mm, mn, at, vec![a]))
            }
            E::Vmap { .. } => {
                let v = sub(self, 0)?;
                let Ty::Vector {
                    item,
                    min_len,
                    max_len,
                    ..
                } = v.ty.clone()
                else {
                    return self.err("TYPE_MISMATCH", at, "vmap requires a vector");
                };
                self.scopes.push((*item, false));
                let b = sub(self, 1);
                self.scopes.pop();
                let b = b?;
                if b.may_missing || b.may_null {
                    self.warn(
                        "TYPE_OPERAND_MAY_BE_ABSENT",
                        at,
                        "vmap body may produce missing/null; evaluation fails then",
                    );
                }
                let t = Ty::Vector {
                    item: Box::new(b.ty.clone()),
                    min_len,
                    max_len,
                    unique: false,
                };
                let (mm, mn) = (v.may_missing, v.may_null);
                Some(n(Op::Vmap, t, mm, mn, at, vec![v, b]))
            }
            E::Split { sep, max_parts, .. } => {
                let v = sub(self, 0)?;
                if !v.ty.is_stringy() {
                    return self.err("TYPE_MISMATCH", at, "split requires a string");
                }
                if sep.is_empty() {
                    return self.err(
                        "DSL_SPLIT",
                        at,
                        "split separator must be a non-empty literal",
                    );
                }
                if *max_parts == 0 || *max_parts > MAX_SPLIT_PARTS {
                    let m = format!("max_parts must be between 1 and {MAX_SPLIT_PARTS}");
                    return self.err("DSL_SPLIT", at, m);
                }
                let t = Ty::Vector {
                    item: Box::new(Ty::string()),
                    min_len: 1,
                    max_len: Some(*max_parts),
                    unique: false,
                };
                let op = Op::Split {
                    sep: sep.clone(),
                    max_parts: *max_parts,
                };
                let (mm, mn) = (v.may_missing, v.may_null);
                Some(n(op, t, mm, mn, at, vec![v]))
            }
            E::Filter { loss, .. } => {
                let v = sub(self, 0)?;
                let Ty::Vector { item, max_len, .. } = v.ty.clone() else {
                    return self.err("TYPE_MISMATCH", at, "filter requires a vector");
                };
                self.declared_loss(loss, "filter", at)?;
                self.scopes.push((*item.clone(), false));
                let p = sub(self, 1);
                self.scopes.pop();
                let p = p?;
                if p.ty != Ty::Bool {
                    return self.err("TYPE_MISMATCH", at, "filter predicate must be boolean");
                }
                self.absent_warn(&p, "filter predicate", at);
                let t = Ty::Vector {
                    item,
                    min_len: 0,
                    max_len,
                    unique: false,
                };
                let (mm, mn) = (v.may_missing, v.may_null);
                let op = Op::Filter { loss: loss.clone() };
                Some(n(op, t, mm, mn, at, vec![v, p]))
            }
            E::Fold { loss, .. } => {
                let v = sub(self, 0)?;
                let Ty::Vector { item, .. } = v.ty.clone() else {
                    return self.err("TYPE_MISMATCH", at, "fold requires a vector");
                };
                self.declared_loss(loss, "fold", at)?;
                let i = sub(self, 1)?;
                if i.may_missing || i.may_null {
                    self.warn(
                        "TYPE_OPERAND_MAY_BE_ABSENT",
                        at,
                        "fold init may be missing/null; evaluation fails then",
                    );
                }
                // The accumulator keeps the init's kind but not its literal range.
                let acc_ty = match &i.ty {
                    Ty::Int { .. } => Ty::int(),
                    Ty::Decimal { scale, .. } => dec_ty(*scale),
                    Ty::Enum { .. } => Ty::string(),
                    Ty::Null => {
                        return self.err("TYPE_MISMATCH", at, "fold init must not be null");
                    }
                    t => t.clone(),
                };
                self.scopes.push((*item, false));
                self.scopes.push((acc_ty.clone(), true));
                let b = sub(self, 2);
                self.scopes.pop();
                self.scopes.pop();
                let b = b?;
                if let Err(m) = assignable(&b.ty, &acc_ty) {
                    let m = format!("fold body does not fit the accumulator type: {m}");
                    return self.err("TYPE_MISMATCH", at, m);
                }
                if b.may_missing || b.may_null {
                    self.warn(
                        "TYPE_OPERAND_MAY_BE_ABSENT",
                        at,
                        "fold body may produce missing/null; evaluation fails then",
                    );
                }
                let (mm, mn) = (v.may_missing, v.may_null);
                let op = Op::Fold { loss: loss.clone() };
                Some(n(op, acc_ty, mm, mn, at, vec![v, i, b]))
            }
            E::Join { .. } | E::Lookup { .. } => self.check_keyed(e, at),
            E::MatchTag { .. } => self.check_match_tag(e, at),
            E::Tagged {
                discriminator,
                tag,
                fields,
            } => {
                if discriminator.is_empty() || tag.is_empty() {
                    return self.err("DSL_TAGGED", at, "discriminator and tag must not be empty");
                }
                if fields.contains_key(discriminator) {
                    let m = format!("'{discriminator}' is the discriminator and is set from 'tag'");
                    return self.err("DSL_TAGGED", at, m);
                }
                let mut args = vec![];
                let mut fs = vec![];
                for (i, k) in fields.keys().enumerate() {
                    let c = sub(self, i)?;
                    fs.push(Field::new(k, c.ty.clone(), !c.may_missing, c.may_null));
                    args.push(c);
                }
                let ty = Ty::TaggedUnion {
                    discriminator: discriminator.clone(),
                    cases: vec![UnionCase {
                        tag: tag.clone(),
                        ty: Ty::Record {
                            fields: fs,
                            closed: true,
                        },
                    }],
                };
                let op = Op::Tagged {
                    discriminator: discriminator.clone(),
                    tag: tag.clone(),
                    names: fields.keys().cloned().collect(),
                };
                Some(n(op, ty, false, false, at, args))
            }
        }
    }

    /// `join` and `lookup`: bounded key matching between vectors of records.
    fn check_keyed(&mut self, e: &Expr, at: &str) -> Option<Node> {
        match e {
            Expr::Join {
                left,
                right,
                on,
                max_matches,
                keep_unmatched,
                loss,
            } => {
                let l = self.check(left, &format!("{at}/left"))?;
                let r = self.check(right, &format!("{at}/right"))?;
                self.declared_loss(loss, "join", at)?;
                if *max_matches == 0 || *max_matches > MAX_JOIN_MATCHES {
                    let m = format!("max_matches must be between 1 and {MAX_JOIN_MATCHES}");
                    return self.err("DSL_JOIN", at, m);
                }
                let (left_key, right_key) = (path_of(&on.left), path_of(&on.right));
                let (li, lk) = self.key_type(&l.ty, &left_key, "left", at)?;
                let (ri, rk) = self.key_type(&r.ty, &right_key, "right", at)?;
                self.comparable_keys(&lk, &rk, at)?;
                let (lmin, lmax) = match &l.ty {
                    Ty::Vector {
                        min_len, max_len, ..
                    } => (*min_len, *max_len),
                    _ => (0, None),
                };
                let t = Ty::Vector {
                    item: Box::new(Ty::Record {
                        fields: vec![
                            Field::new("left", li, true, false),
                            Field::new("right", ri, !keep_unmatched, false),
                        ],
                        closed: true,
                    }),
                    min_len: if *keep_unmatched { lmin } else { 0 },
                    max_len: lmax.and_then(|m| m.checked_mul(*max_matches)),
                    unique: false,
                };
                let op = Op::Join {
                    left_key,
                    right_key,
                    max_matches: *max_matches,
                    keep_unmatched: *keep_unmatched,
                    loss: loss.clone(),
                };
                let (mm, mn) = (l.may_missing || r.may_missing, l.may_null || r.may_null);
                Some(n(op, t, mm, mn, at, vec![l, r]))
            }
            Expr::Lookup { value, key, find } => {
                let v = self.check(value, &format!("{at}/value"))?;
                let f = self.check(find, &format!("{at}/find"))?;
                let key = path_of(key);
                let (item, k) = self.key_type(&v.ty, &key, "item", at)?;
                self.comparable_keys(&k, &f.ty, at)?;
                self.absent_warn(&f, "lookup key", at);
                let mn = v.may_null;
                // No matching item is missing, so the result is always optional.
                Some(n(Op::Lookup { key }, item, true, mn, at, vec![v, f]))
            }
            _ => self.err("TYPE_INTERNAL", at, "not a keyed operation"),
        }
    }

    /// `match_tag`: exhaustive case analysis of a closed tagged union.
    fn check_match_tag(&mut self, e: &Expr, at: &str) -> Option<Node> {
        let Expr::MatchTag {
            value,
            cases,
            default,
        } = e
        else {
            return self.err("TYPE_INTERNAL", at, "not a match_tag");
        };
        let v = self.check(value, &format!("{at}/value"))?;
        let Ty::TaggedUnion {
            discriminator,
            cases: tcases,
        } = v.ty.clone()
        else {
            let m = format!("match_tag expects a tagged union, got {}", v.ty.kind_name());
            return self.err("TYPE_MISMATCH", at, m);
        };
        for k in cases.keys() {
            if !tcases.iter().any(|c| &c.tag == k) {
                let known: Vec<&String> = tcases.iter().map(|c| &c.tag).collect();
                let m = format!("case '{k}' is not a tag of the union {known:?}");
                return self.err("DSL_ENUM_CASE_UNKNOWN", at, m);
            }
        }
        let uncovered: Vec<UnionCase> = tcases
            .iter()
            .filter(|c| !cases.contains_key(&c.tag))
            .cloned()
            .collect();
        if !uncovered.is_empty() && default.is_none() {
            let names: Vec<&String> = uncovered.iter().map(|c| &c.tag).collect();
            let m = format!("match_tag does not cover {names:?} and has no default");
            return self.err("TYPE_NON_EXHAUSTIVE", at, m);
        }
        if uncovered.is_empty() && default.is_some() {
            self.warn(
                "DSL_UNREACHABLE_DEFAULT",
                at,
                "default is unreachable: all tags are covered",
            );
        }
        // (body expression, its location, the type of `item` in it)
        let mut bodies: Vec<(&Expr, String, Ty)> = vec![];
        for (tag, body) in cases {
            let case = tcases.iter().find(|c| &c.tag == tag)?;
            let Some(t) = Ty::union_case_record(&discriminator, case) else {
                let m = format!("union case '{tag}' has an unsupported type");
                return self.err("TYPE_OPAQUE", at, m);
            };
            let seg = tag.replace('~', "~0").replace('/', "~1");
            bodies.push((body, format!("{at}/cases/{seg}"), t));
        }
        if let Some(d) = default {
            let rest = if uncovered.is_empty() {
                tcases
            } else {
                uncovered
            };
            let t = Ty::TaggedUnion {
                discriminator: discriminator.clone(),
                cases: rest,
            };
            bodies.push((d.as_ref(), format!("{at}/default"), t));
        }
        let (mut mm, mut mn) = (v.may_missing, v.may_null);
        let mut ty: Option<Ty> = None;
        let mut args = vec![v];
        for (body, bat, item) in bodies {
            self.scopes.push((item, false));
            let b = self.check(body, &bat);
            self.scopes.pop();
            let b = b?;
            mm |= b.may_missing;
            mn |= b.may_null;
            let u = match &ty {
                None => Some(b.ty.clone()),
                Some(t) => unify(t, &b.ty),
            };
            if u.is_none() {
                return self.err(
                    "TYPE_MISMATCH",
                    at,
                    "match_tag cases have incompatible result types",
                );
            }
            ty = u;
            args.push(b);
        }
        let Some(ty) = ty else {
            return self.err("DSL_ARITY", at, "match_tag needs at least one case");
        };
        let op = Op::MatchTag {
            discriminator,
            tags: cases.keys().cloned().collect(),
            has_default: default.is_some(),
        };
        Some(n(op, ty, mm, mn, at, args))
    }

    /// Item type of vector type `t` and the type of the scalar key at `path` inside it.
    fn key_type(&mut self, t: &Ty, path: &[String], side: &str, at: &str) -> Option<(Ty, Ty)> {
        let mut bad = |m: String| {
            self.diags.push(Diagnostic::error("TYPE_MISMATCH", at, m));
            None
        };
        let Ty::Vector { item, .. } = t else {
            return bad(format!(
                "{side} operand must be a vector, got {}",
                t.kind_name()
            ));
        };
        if !matches!(**item, Ty::Record { .. }) {
            return bad(format!(
                "{side} items must be records, got {}",
                item.kind_name()
            ));
        }
        if path.is_empty() {
            return bad(format!("{side} key path is empty"));
        }
        let (k, mm, mn) = self.walk_path(item, path, at)?;
        if mm || mn {
            let m = format!(
                "{side} key '{}' may be missing/null; evaluation then fails (checked by the totality obligation)",
                path.join(".")
            );
            self.warn("TYPE_OPERAND_MAY_BE_ABSENT", at, m);
        }
        Some(((**item).clone(), k))
    }

    /// Keys of a `join`/`lookup` are scalars of the same kind; identifiers of different
    /// declared namespaces never match implicitly.
    fn comparable_keys(&mut self, a: &Ty, b: &Ty, at: &str) -> Option<()> {
        let ok = (a.is_numeric() && b.is_numeric())
            || (a.is_stringy() && b.is_stringy())
            || (*a == Ty::Bool && *b == Ty::Bool);
        let m = if !ok {
            format!(
                "cannot match keys of type {} and {}",
                a.kind_name(),
                b.kind_name()
            )
        } else if let (Ty::Identifier { namespace: x, .. }, Ty::Identifier { namespace: y, .. }) =
            (a, b)
            && !x.is_empty()
            && !y.is_empty()
            && x != y
        {
            format!(
                "key namespace '{x}' is not namespace '{y}'; an explicit cast_exact (reviewed identity relation) is required"
            )
        } else {
            return Some(());
        };
        self.diags.push(Diagnostic::error("TYPE_MISMATCH", at, m));
        None
    }

    fn declared_loss(&mut self, loss: &str, op: &str, at: &str) -> Option<()> {
        if loss.trim().is_empty() {
            let m = format!("{op} drops information; declare it in 'loss'");
            self.err("DSL_LOSS_UNDECLARED", at, m);
            return None;
        }
        Some(())
    }

    fn check_lit(
        &mut self,
        value: &serde_json::Value,
        hint: Option<&str>,
        at: &str,
    ) -> Option<Node> {
        use serde_json::Value as J;
        let t = match (value, hint) {
            (J::Null, _) => Ty::Null,
            (J::Bool(_), None | Some("bool")) => Ty::Bool,
            (J::Number(num), h) => {
                let txt = num.to_string();
                let (u, s) = match parse_decimal(&txt) {
                    Ok(x) => x,
                    Err(m) => return self.err("TYPE_LITERAL", at, m),
                };
                if !crate::decimal::in_i64(u) {
                    return self.err("TYPE_LITERAL", at, "literal outside 64-bit range");
                }
                if h.is_some() && !matches!(h, Some("decimal" | "int")) {
                    return self.err(
                        "TYPE_LITERAL",
                        at,
                        "number literal type must be int or decimal",
                    );
                }
                let is_dec = h == Some("decimal") || txt.contains(['.', 'e', 'E']);
                if is_dec {
                    if s > crate::decimal::MAX_SCALE {
                        return self.err("TYPE_LITERAL", at, "literal scale exceeds 18");
                    }
                    dec_ty(s)
                } else {
                    Ty::Int {
                        min: Some(u as i64),
                        max: Some(u as i64),
                    }
                }
            }
            (J::String(s), None | Some("enum") | Some("string")) => Ty::Enum {
                values: vec![s.clone()],
            },
            (J::String(s), Some("date")) => {
                if crate::schema::parse_date(s).is_none() {
                    return self.err("TYPE_LITERAL", at, "invalid date literal");
                }
                Ty::Date
            }
            (J::String(s), Some("timestamp")) => {
                // The literal's own profile, so a narrower target profile stays assignable.
                let Some((digits, utc)) = crate::schema::timestamp_profile_of(s) else {
                    return self.err("TYPE_LITERAL", at, "invalid timestamp literal");
                };
                Ty::Timestamp {
                    precision: Some(digits),
                    offset: if utc {
                        crate::schema::TsOffset::Utc
                    } else {
                        crate::schema::TsOffset::Required
                    },
                }
            }
            (J::String(s), Some("decimal")) => match parse_decimal(s) {
                Ok((u, _)) if !crate::decimal::in_i64(u) => {
                    return self.err("TYPE_LITERAL", at, "literal outside 64-bit range");
                }
                Ok((_, sc)) if sc > crate::decimal::MAX_SCALE => {
                    return self.err("TYPE_LITERAL", at, "literal scale exceeds 18");
                }
                Ok((_, sc)) => dec_ty(sc),
                Err(m) => return self.err("TYPE_LITERAL", at, m),
            },
            _ => {
                return self.err(
                    "TYPE_LITERAL",
                    at,
                    "unsupported literal (use record/vector ops for composite values)",
                );
            }
        };
        // Decimal text accepted by `parse_decimal` (" 2.5", "+1.5", "1.", ".5") is not always
        // valid JSON number syntax: store the canonical rendering instead.
        let v = match (&t, value) {
            (Ty::Decimal { .. }, J::String(s)) => {
                let canon = parse_decimal(s).map(|(u, sc)| fmt_decimal(u, sc));
                match canon.ok().and_then(|c| c.parse().ok()) {
                    Some(num) => J::Number(num),
                    None => return self.err("TYPE_LITERAL", at, "invalid decimal literal"),
                }
            }
            _ => value.clone(),
        };
        let mn = t == Ty::Null;
        Some(n(Op::Lit { value: v }, t, false, mn, at, vec![]))
    }

    /// Check a set of top-level outputs against a target record type.
    pub fn check_outputs(
        &mut self,
        outs: &BTreeMap<String, Expr>,
        target: &Ty,
        base: &str,
    ) -> Vec<Output> {
        let Ty::Record { fields, .. } = target else {
            self.diags.push(Diagnostic::error(
                "TYPE_TARGET",
                base,
                "target entity must be a record",
            ));
            return vec![];
        };
        let mut res = vec![];
        let mut tags: Vec<(String, UnitTag)> = vec![];
        for (k, e) in outs {
            let at = format!("{base}/{k}");
            let Some(f) = fields.iter().find(|f| &f.name == k) else {
                self.diags.push(Diagnostic::error(
                    "TYPE_UNKNOWN_TARGET_FIELD",
                    at,
                    format!("target has no field '{k}'; ContractLens never invents target fields"),
                ));
                continue;
            };
            let before = self.diags.len();
            let Some(node) = self.check(e, &at) else {
                // Never drop an output silently: a failed check must leave an error behind.
                if !has_errors(&self.diags[before..]) {
                    self.diags.push(Diagnostic::error(
                        "TYPE_INTERNAL",
                        &at,
                        "expression could not be type-checked",
                    ));
                }
                continue;
            };
            if let Err(m) = assignable(&node.ty, &f.ty) {
                self.diags
                    .push(Diagnostic::error("TYPE_INCOMPATIBLE", &at, m));
                continue;
            }
            if node.ty == Ty::Null && !f.nullable {
                self.diags.push(Diagnostic::error(
                    "TYPE_INCOMPATIBLE",
                    &at,
                    "null assigned to non-nullable field",
                ));
                continue;
            }
            if node.may_missing && f.required {
                self.warn(
                    "TYPE_MAY_BE_MISSING",
                    &at,
                    "required target field may be missing (target validity obligation)",
                );
            }
            if node.may_null && !f.nullable {
                self.warn(
                    "TYPE_MAY_BE_NULL",
                    &at,
                    "non-nullable target field may be null (target validity obligation)",
                );
            }
            let u = self.check_units_into(&node, f, &at);
            tags.push((k.clone(), u));
            res.push(Output {
                name: k.clone(),
                node,
            });
        }
        let produced: Vec<(&str, &Node)> = res.iter().map(|o| (o.name.as_str(), &o.node)).collect();
        self.check_currencies(&produced, &tags, fields, base);
        for f in fields {
            if f.required && !outs.contains_key(&f.name) {
                self.diags.push(Diagnostic::error(
                    "TYPE_REQUIRED_UNASSIGNED",
                    format!("{base}/{}", f.name),
                    format!("required target field '{}' is not assigned (schema defaults are never applied implicitly)", f.name),
                ));
            }
        }
        res
    }
}

/// Declared unit, dimension and currency source of a value (CL-FR-08, CL-FR-14). `None`
/// means "not annotated" and is compatible with anything; there is no implicit conversion.
#[derive(Clone, Debug, Default, PartialEq)]
struct UnitTag {
    unit: Option<String>,
    dimension: Option<String>,
    /// Where this amount's currency lives (see [`CurSrc`]).
    currency: Option<CurSrc>,
}

/// A value read straight from the data: an input path (`None`) or a path inside the item of
/// the iteration scope at the given depth (`Some(depth)`).
type CurSrc = (Option<u32>, Vec<String>);

/// Whether a type has unit, dimension or currency annotations below its top level.
fn nested_annotated(t: &Ty) -> bool {
    match t {
        Ty::Record { fields, .. } => fields.iter().any(|f| {
            let a = &f.annotations;
            a.unit.is_some()
                || a.dimension.is_some()
                || a.currency_field.is_some()
                || nested_annotated(&f.ty)
        }),
        Ty::Vector { item, .. } => nested_annotated(item),
        Ty::Nullable { of } => nested_annotated(of),
        Ty::TaggedUnion { cases, .. } => cases.iter().any(|c| nested_annotated(&c.ty)),
        _ => false,
    }
}

fn cur_name((d, p): &CurSrc) -> String {
    match d {
        Some(_) => format!("item.{}", p.join(".")),
        None => p.join("."),
    }
}

impl Checker<'_> {
    /// [`Self::join_units`] for operands that are computed with or compared: amounts whose
    /// currency is in different fields are refused, because nothing says the two are equal.
    /// Branches only choose between amounts, and may choose the currency alongside.
    fn join_operands(&mut self, a: UnitTag, b: UnitTag, at: &str) -> UnitTag {
        if let (Some(x), Some(y)) = (&a.currency, &b.currency)
            && x != y
        {
            self.diags.push(Diagnostic::error(
                "TYPE_CURRENCY_MISMATCH",
                at,
                format!(
                    "operands have their currencies in different fields, '{}' and '{}'; convert one amount explicitly (mul by a rate) first",
                    cur_name(x),
                    cur_name(y)
                ),
            ));
        }
        self.join_units(a, b, at)
    }

    fn join_units(&mut self, a: UnitTag, b: UnitTag, at: &str) -> UnitTag {
        let mut pick = |x: Option<String>, y: Option<String>, code: &str, what: &str| match (x, y) {
            (Some(x), Some(y)) if x != y => {
                self.diags.push(Diagnostic::error(
                    code,
                    at,
                    format!("operands have different {what}s '{x}' and '{y}'; convert explicitly (scale_ratio) first"),
                ));
                None
            }
            (x, y) => x.or(y),
        };
        let unit = pick(a.unit, b.unit, "TYPE_UNIT_MISMATCH", "unit");
        let dimension = pick(
            a.dimension,
            b.dimension,
            "TYPE_DIMENSION_MISMATCH",
            "dimension",
        );
        let currency = match (a.currency, b.currency) {
            (Some(x), Some(y)) if x != y => None,
            (x, y) => x.or(y),
        };
        UnitTag {
            unit,
            dimension,
            currency,
        }
    }

    /// The data location a node reads unchanged, if any.
    fn currency_src(&self, n: &Node) -> Option<CurSrc> {
        match &n.op {
            Op::Field { path } => Some((None, path.clone())),
            Op::Item { depth } => Some((Some(*depth), vec![])),
            Op::Get { path } => self.currency_src(&n.args[0]).map(|(d, mut p)| {
                p.extend(path.iter().cloned());
                (d, p)
            }),
            _ => None,
        }
    }

    /// Whether the annotations inside `n.ty` are those of the source data it reads, i.e. the
    /// value is a (part of a) source field rather than something computed.
    fn traced(&self, n: &Node) -> bool {
        match &n.op {
            Op::Field { .. } | Op::Complement { .. } | Op::Lit { .. } => true,
            Op::Get { .. } | Op::Index { .. } | Op::Filter { .. } | Op::Lookup { .. } => {
                self.traced(&n.args[0])
            }
            Op::Item { depth } => self.unit_scopes.get(*depth as usize).is_some_and(|s| s.1),
            _ => false,
        }
    }

    /// Infer the unit tag of a checked node, reporting mixed units inside the expression.
    /// Iteration bodies see the tag of the vector they iterate (`unit_scopes` mirrors the
    /// type checker's scope stack, so `item`/`acc` depths index it directly).
    fn units(&mut self, n: &Node) -> UnitTag {
        let of = |f: &Field| UnitTag {
            unit: f.annotations.unit.clone(),
            dimension: f.annotations.dimension.clone(),
            currency: None,
        };
        match &n.op {
            Op::Field { path } => {
                let input = self.input;
                let Some(f) = input.field_at(path) else {
                    return UnitTag::default();
                };
                let mut u = of(f);
                if let Some(c) = &f.annotations.currency_field {
                    let mut p = path[..path.len() - 1].to_vec();
                    p.extend(path_of(c));
                    u.currency = Some((None, p));
                }
                u
            }
            Op::Complement { path } => self
                .complement
                .and_then(|c| c.field_at(path))
                .map(of)
                .unwrap_or_default(),
            Op::Get { path } => {
                self.units(&n.args[0]);
                let Some(f) = n.args[0].ty.field_at(path) else {
                    return UnitTag::default();
                };
                let mut u = of(f);
                if let (Some(c), Some((d, p))) =
                    (&f.annotations.currency_field, self.currency_src(n))
                {
                    let mut p = p[..p.len() - 1].to_vec();
                    p.extend(path_of(c));
                    u.currency = Some((d, p));
                }
                u
            }
            Op::Item { depth } | Op::Acc { depth } => self
                .unit_scopes
                .get(*depth as usize)
                .map(|s| s.0.clone())
                .unwrap_or_default(),
            // The annotation of a vector field applies to its items.
            Op::Index { .. } => self.units(&n.args[0]),
            Op::Vmap => {
                let v = self.units(&n.args[0]);
                let tr = self.traced(&n.args[0]);
                self.unit_scopes.push((
                    UnitTag {
                        currency: None,
                        ..v
                    },
                    tr,
                ));
                let b = self.units(&n.args[1]);
                self.unit_scopes.pop();
                b
            }
            Op::Filter { .. } => {
                let v = self.units(&n.args[0]);
                let tr = self.traced(&n.args[0]);
                let item = UnitTag {
                    currency: None,
                    ..v.clone()
                };
                self.unit_scopes.push((item, tr));
                self.units(&n.args[1]);
                self.unit_scopes.pop();
                v
            }
            Op::Fold { .. } => {
                let v = self.units(&n.args[0]);
                let tr = self.traced(&n.args[0]);
                let i = self.units(&n.args[1]);
                self.unit_scopes.push((
                    UnitTag {
                        currency: None,
                        ..v
                    },
                    tr,
                ));
                self.unit_scopes.push((i.clone(), false));
                let b = self.units(&n.args[2]);
                self.unit_scopes.pop();
                self.unit_scopes.pop();
                self.join_operands(i, b, &n.at)
            }
            Op::Lookup { .. } => {
                self.units(&n.args[1]);
                self.units(&n.args[0])
            }
            Op::MatchTag { .. } => self.case_units(n, &mut |ck, b| ck.units(b)),
            Op::Neg | Op::Rescale { .. } | Op::CastExact { .. } => self.units(&n.args[0]),
            // Explicit conversions: the unit changes as written by the author, the physical
            // dimension and the currency do not.
            Op::ExactMinorUnits { .. } | Op::FromMinorUnits { .. } | Op::ScaleRatio { .. } => {
                UnitTag {
                    unit: None,
                    ..self.units(&n.args[0])
                }
            }
            Op::If => {
                self.units(&n.args[0]);
                let a = self.units(&n.args[1]);
                let b = self.units(&n.args[2]);
                self.join_units(a, b, &n.at)
            }
            Op::Coalesce { .. } | Op::Add | Op::Sub => {
                let mut acc = self.units(&n.args[0]);
                for a in &n.args[1..] {
                    let b = self.units(a);
                    acc = if matches!(n.op, Op::Coalesce { .. }) {
                        self.join_units(acc, b, &n.at)
                    } else {
                        self.join_operands(acc, b, &n.at)
                    };
                }
                acc
            }
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let a = self.units(&n.args[0]);
                let b = self.units(&n.args[1]);
                self.join_operands(a, b, &n.at);
                UnitTag::default()
            }
            _ => {
                for a in &n.args {
                    self.units(a);
                }
                UnitTag::default()
            }
        }
    }

    /// Unit tag of a `match_tag` node: `f` infers (or checks) each body with the case value in
    /// scope. A currency that lives inside the case value has no location outside the body: it
    /// is reported as unchecked instead of being compared with the wrong field.
    fn case_units(&mut self, n: &Node, f: &mut dyn FnMut(&mut Self, &Node) -> UnitTag) -> UnitTag {
        self.units(&n.args[0]);
        let tr = self.traced(&n.args[0]);
        let depth = self.unit_scopes.len() as u32;
        let mut acc = UnitTag::default();
        for a in &n.args[1..] {
            self.unit_scopes.push((UnitTag::default(), tr));
            let mut b = f(self, a);
            self.unit_scopes.pop();
            if matches!(&b.currency, Some((Some(d), _)) if *d == depth) {
                b.currency = None;
                self.unchecked(&a.at);
            }
            acc = self.join_units(acc, b, &n.at);
        }
        acc
    }

    /// Compare the inferred unit of an output with the target field's annotations, including
    /// the annotated fields nested inside records and vectors.
    fn check_units_into(&mut self, n: &Node, f: &Field, at: &str) -> UnitTag {
        self.check_units_ty(n, Some(&f.annotations), &f.ty, at)
    }

    fn mismatch(&mut self, u: &UnitTag, t: &crate::schema::Annotations, at: &str) {
        if let (Some(su), Some(tu)) = (&u.unit, &t.unit)
            && su != tu
        {
            self.diags.push(Diagnostic::error(
                "TYPE_UNIT_MISMATCH",
                at,
                format!("value in unit '{su}' assigned to a field in unit '{tu}'; implicit unit conversion is not allowed (use scale_ratio)"),
            ));
        }
        if let (Some(sd), Some(td)) = (&u.dimension, &t.dimension)
            && sd != td
        {
            self.diags.push(Diagnostic::error(
                "TYPE_DIMENSION_MISMATCH",
                at,
                format!("value of dimension '{sd}' assigned to a field of dimension '{td}'"),
            ));
        }
    }

    fn unchecked(&mut self, at: &str) {
        self.warn(
            "UNIT_UNCHECKED",
            at,
            "units, dimensions or currencies of this nested value cannot be traced to a source field and are not checked against the target annotations",
        );
    }

    /// Check value `n` against a target of type `ty` whose own annotations are `ann` (`None`
    /// for vector items, which share the annotations of the vector field).
    fn check_units_ty(
        &mut self,
        n: &Node,
        ann: Option<&crate::schema::Annotations>,
        ty: &Ty,
        at: &str,
    ) -> UnitTag {
        let ty = match ty {
            Ty::Nullable { of } => of,
            t => t,
        };
        let structured = matches!(
            ty,
            Ty::Record { .. } | Ty::Vector { .. } | Ty::TaggedUnion { .. }
        );
        // A constructed union case is checked like a record of that case.
        let as_record = match (&n.op, ty) {
            (Op::Record { names }, Ty::Record { fields, .. }) => Some((names, fields)),
            (Op::Tagged { tag, names, .. }, Ty::TaggedUnion { cases, .. }) => {
                match cases.iter().find(|c| &c.tag == tag).map(|c| &c.ty) {
                    Some(Ty::Record { fields, .. }) => Some((names, fields)),
                    _ => None,
                }
            }
            _ => None,
        };
        match (&n.op, ty) {
            (Op::MatchTag { .. }, _) if structured => {
                return self.case_units(n, &mut |ck, b| ck.check_units_ty(b, ann, ty, at));
            }
            _ if as_record.is_some() => {
                let (names, fields) = as_record.expect("checked");
                let mut tags = vec![];
                for (name, a) in names.iter().zip(&n.args) {
                    match fields.iter().find(|x| &x.name == name) {
                        Some(sf) => {
                            let at = format!("{at}/{name}");
                            let u = self.check_units_ty(a, Some(&sf.annotations), &sf.ty, &at);
                            tags.push((name.clone(), u));
                        }
                        None => {
                            self.units(a);
                        }
                    }
                }
                let outs: Vec<(&str, &Node)> =
                    names.iter().map(String::as_str).zip(&n.args).collect();
                self.check_currencies(&outs, &tags, fields, at);
                return UnitTag::default();
            }
            (Op::Vmap, Ty::Vector { item, .. }) => {
                let v = self.units(&n.args[0]);
                let tr = self.traced(&n.args[0]);
                self.unit_scopes.push((
                    UnitTag {
                        currency: None,
                        ..v
                    },
                    tr,
                ));
                let b = self.check_units_ty(&n.args[1], ann, item, &format!("{at}/*"));
                self.unit_scopes.pop();
                return b;
            }
            (Op::Vector, Ty::Vector { item, .. }) => {
                for (i, a) in n.args.iter().enumerate() {
                    self.check_units_ty(a, ann, item, &format!("{at}/{i}"));
                }
                return UnitTag::default();
            }
            (Op::If, _) if structured => {
                self.units(&n.args[0]);
                let a = self.check_units_ty(&n.args[1], ann, ty, at);
                let b = self.check_units_ty(&n.args[2], ann, ty, at);
                return self.join_units(a, b, &n.at);
            }
            (Op::Coalesce { .. }, _) if structured => {
                let mut acc = self.check_units_ty(&n.args[0], ann, ty, at);
                for a in &n.args[1..] {
                    let b = self.check_units_ty(a, ann, ty, at);
                    acc = self.join_units(acc, b, &n.at);
                }
                return acc;
            }
            _ => {}
        }
        let u = self.units(n);
        if let Some(t) = ann {
            self.mismatch(&u, t, at);
            // A field of a computed record has no traceable annotations.
            let wants = (t.unit.is_some() && u.unit.is_none())
                || (t.dimension.is_some() && u.dimension.is_none());
            if wants && matches!(n.op, Op::Get { .. }) && !self.traced(&n.args[0]) {
                self.unchecked(at);
            }
        }
        if nested_annotated(ty) {
            if self.traced(n) {
                self.compare_nested(&n.ty, ty, at);
            } else {
                self.unchecked(at);
            }
        }
        u
    }

    /// Pairwise comparison of the annotated fields of a source type copied as a whole into a
    /// target type (records by field name, vectors by item).
    fn compare_nested(&mut self, s: &Ty, t: &Ty, at: &str) {
        match (s, t) {
            (Ty::Record { fields: sf, .. }, Ty::Record { fields: tf, .. }) => {
                for tfield in tf {
                    let Some(sfield) = sf.iter().find(|x| x.name == tfield.name) else {
                        continue;
                    };
                    let at = format!("{at}/{}", tfield.name);
                    let (sa, ta) = (&sfield.annotations, &tfield.annotations);
                    let u = UnitTag {
                        unit: sa.unit.clone(),
                        dimension: sa.dimension.clone(),
                        currency: None,
                    };
                    self.mismatch(&u, ta, &at);
                    if let (Some(sc), Some(tc)) = (&sa.currency_field, &ta.currency_field)
                        && sc != tc
                    {
                        self.diags.push(Diagnostic::error(
                            "TYPE_CURRENCY_MISMATCH",
                            &at,
                            format!("the amount's currency is in source field '{sc}', but the copied record keeps the target currency in '{tc}'"),
                        ));
                    }
                    self.compare_nested(&sfield.ty, &tfield.ty, &at);
                }
            }
            (Ty::Vector { item: a, .. }, Ty::Vector { item: b, .. }) => {
                self.compare_nested(a, b, &format!("{at}/*"));
            }
            (Ty::Nullable { of }, t) => self.compare_nested(of, t, at),
            (s, Ty::Nullable { of }) => self.compare_nested(s, of, at),
            (Ty::TaggedUnion { cases: a, .. }, Ty::TaggedUnion { cases: b, .. }) => {
                for x in b {
                    if let Some(c) = a.iter().find(|c| c.tag == x.tag) {
                        self.compare_nested(&c.ty, &x.ty, &format!("{at}/<{}>", x.tag));
                    }
                }
            }
            _ => {}
        }
    }

    /// A target amount whose currency lives in a sibling field must take that currency from
    /// the source amount's own currency field (top-level outputs and record literals).
    fn check_currencies(
        &mut self,
        outs: &[(&str, &Node)],
        tags: &[(String, UnitTag)],
        fields: &[Field],
        base: &str,
    ) {
        for (name, u) in tags {
            let Some(f) = fields.iter().find(|f| &f.name == name) else {
                continue;
            };
            let (Some(tc), Some(sc)) = (&f.annotations.currency_field, &u.currency) else {
                continue;
            };
            let ok = outs
                .iter()
                .any(|(o, node)| *o == tc.as_str() && self.currency_src(node).as_ref() == Some(sc));
            if !ok {
                self.diags.push(Diagnostic::error(
                    "TYPE_CURRENCY_MISMATCH",
                    format!("{base}/{tc}"),
                    format!(
                        "'{name}' is an amount in the currency of source field '{}'; target currency field '{tc}' must be assigned from it",
                        cur_name(sc)
                    ),
                ));
            }
        }
    }
}

/// Retained schema elements that describe relationships rather than payload values.
const NON_VALUE_STRUCTURE: &[&str] = &["NavigationProperty"];

/// Shape of a `plugin` node: names, a full digest pin, and types that can be validated at the
/// plugin boundary (CL-FR-35).
fn plugin_op_shape(
    plugin: &str,
    operation: &str,
    digest: &str,
    input: &Ty,
    returns: &Ty,
) -> Result<(), (&'static str, String)> {
    use crate::plugin_op::{boundary_type, is_digest, is_name};
    if !is_name(plugin) || !is_name(operation) {
        return Err((
            "PLUGIN_OP_NAME",
            "plugin and operation names must match [a-z][a-z0-9_-]{0,63}".into(),
        ));
    }
    if !is_digest(digest) {
        return Err((
            "PLUGIN_UNPINNED",
            "a plugin operation needs `digest: sha256:<64 lowercase hex>` of the plugin module"
                .into(),
        ));
    }
    if matches!(returns, Ty::Decimal { scale, .. } if *scale > crate::decimal::MAX_SCALE) {
        return Err(("TYPE_SCALE", "scale exceeds 18".into()));
    }
    for (what, ty) in [("operand", input), ("returns", returns)] {
        boundary_type(ty).map_err(|m| ("TYPE_MISMATCH", format!("plugin {what}: {m}")))?;
    }
    Ok(())
}

/// Narrow a record type with approved domain rules. Returns assumptions for the report.
pub fn apply_domain(
    ty: &mut Ty,
    rules: &BTreeMap<String, DomainRule>,
    base: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<String> {
    let mut assumptions = vec![];
    for (p, r) in rules {
        let at = format!("{base}/{p}");
        if p == ROOT_KEY {
            let rule_json = serde_json::to_value(r).unwrap_or_default();
            assumptions.push(format!(
                "domain {p}: {}",
                crate::value::canonical_json(&rule_json)
            ));
            let mut errs: Vec<String> = inapplicable_rule_keys(r, ty)
                .into_iter()
                .map(|k| format!("'{k}' does not apply to the root record"))
                .collect();
            if r.required || r.not_null {
                errs.push("'required' and 'notNull' do not apply to the root record".into());
            }
            match &mut *ty {
                Ty::Record { closed, .. } => *closed |= r.closed,
                t => errs.push(format!(
                    "'{ROOT_KEY}' names the root, which is a {}",
                    t.kind_name()
                )),
            }
            for m in errs {
                diags.push(Diagnostic::error("DOMAIN_INVALID", &at, m));
            }
            continue;
        }
        let path = path_of(p);
        let Some(f) = ty.field_at_mut(&path) else {
            diags.push(Diagnostic::error(
                "DOMAIN_UNKNOWN_FIELD",
                at,
                format!("domain rule for unknown field '{p}'"),
            ));
            continue;
        };
        let rule_json = serde_json::to_value(r).unwrap_or_default();
        assumptions.push(format!(
            "domain {p}: {}",
            crate::value::canonical_json(&rule_json)
        ));
        if r.required {
            f.required = true;
        }
        if r.not_null {
            f.nullable = false;
        }
        // A rule key that does not apply to the field's type would be recorded as an approved
        // assumption without restricting anything; reject it instead of ignoring it.
        let mut errs: Vec<String> = inapplicable_rule_keys(r, &f.ty)
            .into_iter()
            .map(|k| format!("'{k}' does not apply to a {} field", f.ty.kind_name()))
            .collect();
        match &mut f.ty {
            Ty::Int { min, max } => {
                if let Some(s) = &r.min {
                    match int_bound(s) {
                        Some(v) => *min = Some(min.map_or(v, |o| o.max(v))),
                        None => errs.push(format!("bound '{s}' is not an integer")),
                    }
                }
                if let Some(s) = &r.max {
                    match int_bound(s) {
                        Some(v) => *max = Some(max.map_or(v, |o| o.min(v))),
                        None => errs.push(format!("bound '{s}' is not an integer")),
                    }
                }
            }
            t @ Ty::Decimal { .. } => {
                let (lo, hi) = t.decimal_unit_bounds().unwrap_or((0, 0));
                let Ty::Decimal {
                    scale,
                    min,
                    max,
                    max_fraction_digits,
                    ..
                } = t
                else {
                    unreachable!()
                };
                let (mut nlo, mut nhi) = (lo, hi);
                if let Some(s) = &r.min {
                    match parse_decimal(s)
                        .ok()
                        .and_then(|(u, sc)| rescale_exact(u, sc, *scale))
                    {
                        Some(v) => nlo = nlo.max(v),
                        None => errs.push(format!("min '{s}' not representable at scale {scale}")),
                    }
                }
                if let Some(s) = &r.max {
                    match parse_decimal(s)
                        .ok()
                        .and_then(|(u, sc)| rescale_exact(u, sc, *scale))
                    {
                        Some(v) => nhi = nhi.min(v),
                        None => errs.push(format!("max '{s}' not representable at scale {scale}")),
                    }
                }
                // Spec 7.1 form: bounds in minor units at `decimalScale`, i.e. the exact
                // decimal `minor * 10^-decimalScale` (no rounding: an unrepresentable bound is
                // an error, like `min`/`max`).
                let minor = [
                    ("minMinor", r.min_minor, true),
                    ("maxMinor", r.max_minor, false),
                ];
                for (key, m, is_min) in minor {
                    let Some(m) = m else { continue };
                    let Some(ds) = r.decimal_scale else {
                        errs.push(format!(
                            "'{key}' needs 'decimalScale' (the scale of the minor unit)"
                        ));
                        continue;
                    };
                    if ds > crate::decimal::MAX_SCALE {
                        continue; // reported below
                    }
                    match rescale_exact(m as i128, ds, *scale) {
                        Some(v) if is_min => nlo = nlo.max(v),
                        Some(v) => nhi = nhi.min(v),
                        None => errs.push(format!(
                            "{key} {m} at decimalScale {ds} ({}) is not representable at scale {scale}",
                            fmt_decimal(m as i128, ds)
                        )),
                    }
                }
                if r.min.is_some()
                    || r.max.is_some()
                    || r.min_minor.is_some()
                    || r.max_minor.is_some()
                {
                    *min = Some(fmt_decimal(nlo, *scale));
                    *max = Some(fmt_decimal(nhi, *scale));
                }
                match (r.max_fraction_digits, r.decimal_scale) {
                    (_, Some(ds)) if ds > crate::decimal::MAX_SCALE => {
                        errs.push(format!("'decimalScale' {ds} exceeds the maximum scale 18"));
                    }
                    (Some(a), Some(b)) if a != b => {
                        errs.push(format!(
                            "'maxFractionDigits' {a} and 'decimalScale' {b} disagree"
                        ));
                    }
                    (a, b) => {
                        if let Some(fd) = a.or(b) {
                            *max_fraction_digits =
                                Some(max_fraction_digits.map_or(fd, |o| o.min(fd)));
                        }
                    }
                }
            }
            Ty::Enum { values } => {
                if let Some(vs) = &r.values {
                    for v in vs {
                        if !values.contains(v) {
                            errs.push(format!("'{v}' is not a value of the enum"));
                        }
                    }
                    values.retain(|x| vs.contains(x));
                }
            }
            t @ (Ty::String { .. } | Ty::Identifier { .. }) => {
                if let Some(m) = r.max_len
                    && let Ty::String { max_len, .. } | Ty::Identifier { max_len, .. } = t
                {
                    *max_len = Some(max_len.map_or(m, |o| o.min(m)));
                }
                if let Some(vs) = &r.values {
                    for v in vs {
                        if let Err(m) = t.check_string(v) {
                            errs.push(format!("'{v}': {m}"));
                        }
                    }
                    *t = Ty::Enum {
                        values: vs
                            .iter()
                            .cloned()
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect(),
                    };
                }
            }
            Ty::Vector {
                min_len, max_len, ..
            } => {
                if let Some(m) = r.min_items {
                    *min_len = (*min_len).max(m);
                }
                if let Some(m) = r.max_items {
                    *max_len = Some(max_len.map_or(m, |o| o.min(m)));
                }
            }
            Ty::Record { closed, .. } => *closed |= r.closed,
            _ => {}
        }
        for m in errs {
            diags.push(Diagnostic::error("DOMAIN_INVALID", &at, m));
        }
    }
    assumptions
}

/// Keys of a domain rule that have no effect on a field of type `ty`.
fn inapplicable_rule_keys(r: &DomainRule, ty: &Ty) -> Vec<&'static str> {
    let (bounds, fraction, values, len, items) = match ty {
        Ty::Int { .. } => (true, false, false, false, false),
        Ty::Decimal { .. } => (true, true, false, false, false),
        Ty::Enum { .. } => (false, false, true, false, false),
        Ty::String { .. } | Ty::Identifier { .. } => (false, false, true, true, false),
        Ty::Vector { .. } => (false, false, false, false, true),
        _ => (false, false, false, false, false),
    };
    let record = matches!(ty, Ty::Record { .. });
    let mut out = vec![];
    let mut chk = |present: bool, allowed: bool, k: &'static str| {
        if present && !allowed {
            out.push(k);
        }
    };
    chk(r.min.is_some(), bounds, "min");
    chk(r.max.is_some(), bounds, "max");
    chk(
        r.max_fraction_digits.is_some(),
        fraction,
        "maxFractionDigits",
    );
    chk(r.values.is_some(), values, "values");
    chk(r.max_len.is_some(), len, "maxLen");
    chk(r.min_items.is_some(), items, "minItems");
    chk(r.max_items.is_some(), items, "maxItems");
    chk(r.closed, record, "closed");
    chk(r.decimal_scale.is_some(), fraction, "decimalScale");
    chk(r.min_minor.is_some(), fraction, "minMinor");
    chk(r.max_minor.is_some(), fraction, "maxMinor");
    out
}

fn int_bound(s: &str) -> Option<i64> {
    let (u, sc) = parse_decimal(s).ok()?;
    let v = rescale_exact(u, sc, 0)?;
    if crate::decimal::in_i64(v) {
        Some(v as i64)
    } else {
        None
    }
}

/// Resolved inputs for compilation.
pub struct CompileInput<'a> {
    pub spec: &'a MappingSpec,
    pub source: &'a SchemaIr,
    pub target: &'a SchemaIr,
}

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::PreserveSelected => "preserve_selected",
        Mode::Bijective => "bijective",
        Mode::Lens => "lens",
        Mode::ExplicitLoss => "explicit_loss",
    }
}

/// Number of type nodes of a resolved type (records, vectors and leaves).
pub fn type_nodes(t: &Ty) -> usize {
    1 + match t {
        Ty::Record { fields, .. } => fields.iter().map(|f| type_nodes(&f.ty)).sum(),
        Ty::Vector { item, .. } => type_nodes(item),
        Ty::Nullable { of } => type_nodes(of),
        Ty::TaggedUnion { cases, .. } => cases.iter().map(|c| type_nodes(&c.ty)).sum(),
        _ => 0,
    }
}

fn join(p: &str, name: &str) -> String {
    if p.is_empty() {
        name.to_string()
    } else {
        format!("{p}.{name}")
    }
}

/// Open records reachable in a type, as `(display path, domain-rule key)`. The root is
/// [`ROOT_KEY`]; a record inside a vector item has no domain-rule key (only the schema can close
/// it). Opaque parts are reported elsewhere and not walked.
fn open_records(t: &Ty) -> Vec<(String, Option<String>)> {
    fn go(t: &Ty, p: &str, addressable: bool, out: &mut Vec<(String, Option<String>)>) {
        match t {
            Ty::Record { fields, closed } => {
                if !closed {
                    let shown = if p.is_empty() { ROOT_KEY } else { p };
                    out.push((shown.to_string(), addressable.then(|| shown.to_string())));
                }
                for f in fields {
                    go(&f.ty, &join(p, &f.name), addressable, out);
                }
            }
            Ty::Vector { item, .. } => go(item, &format!("{p}[]"), false, out),
            Ty::Nullable { of } => go(of, p, false, out),
            Ty::TaggedUnion { cases, .. } => {
                for c in cases {
                    go(&c.ty, &format!("{p}<{}>", c.tag), false, out);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    go(t, "", true, &mut out);
    out
}

/// Paths classified as PII inside a retained value: the field itself and every nested record
/// field or vector item below it.
fn pii_paths(f: &Field, p: &str) -> Vec<String> {
    fn go(t: &Ty, p: &str, out: &mut Vec<String>) {
        match t {
            Ty::Record { fields, .. } => {
                for f in fields {
                    let q = join(p, &f.name);
                    if f.annotations.pii {
                        out.push(q.clone());
                    }
                    go(&f.ty, &q, out);
                }
            }
            Ty::Vector { item, .. } => go(item, &format!("{p}[]"), out),
            Ty::Nullable { of } => go(of, p, out),
            Ty::TaggedUnion { cases, .. } => {
                for c in cases {
                    go(&c.ty, &format!("{p}<{}>", c.tag), out);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    if f.annotations.pii {
        out.push(p.to_string());
    }
    go(&f.ty, p, &mut out);
    out
}

/// Whether a source path may be missing or null (some step is optional or nullable).
fn path_optional(t: &Ty, path: &[String]) -> bool {
    let mut cur = t;
    for p in path {
        let Ty::Record { fields, .. } = cur else {
            return true;
        };
        let Some(f) = fields.iter().find(|f| &f.name == p) else {
            return true;
        };
        if !f.required || f.nullable {
            return true;
        }
        cur = &f.ty;
    }
    false
}

/// Numeric fields whose runtime domain is narrower than the schema states: integers without
/// declared bounds are limited to 64 bits, decimals to 18 significant digits (CL-NFR-03, no
/// silent proof extension). Returns `(unbounded integers, (decimal path, precision))`.
fn narrowed_numbers(t: &Ty) -> (Vec<String>, Vec<(String, u32)>) {
    fn go(t: &Ty, p: &str, ints: &mut Vec<String>, decs: &mut Vec<(String, u32)>) {
        let shown = || {
            if p.is_empty() {
                ROOT_KEY.to_string()
            } else {
                p.to_string()
            }
        };
        match t {
            Ty::Int { min, max } if min.is_none() || max.is_none() => ints.push(shown()),
            Ty::Decimal { precision, .. } if *precision > crate::decimal::MAX_SCALE => {
                decs.push((shown(), *precision))
            }
            Ty::Record { fields, .. } => {
                for f in fields {
                    go(&f.ty, &join(p, &f.name), ints, decs);
                }
            }
            Ty::Vector { item, .. } => go(item, &format!("{p}[]"), ints, decs),
            Ty::Nullable { of } => go(of, p, ints, decs),
            Ty::TaggedUnion { cases, .. } => {
                for c in cases {
                    go(&c.ty, &format!("{p}<{}>", c.tag), ints, decs);
                }
            }
            _ => {}
        }
    }
    let (mut ints, mut decs) = (vec![], vec![]);
    go(t, "", &mut ints, &mut decs);
    (ints, decs)
}

/// At most `n` names, then a count of the rest (keeps assumptions bounded and deterministic).
fn some_names(v: &[String], n: usize) -> String {
    let mut s = v.iter().take(n).cloned().collect::<Vec<_>>().join(", ");
    if v.len() > n {
        s.push_str(&format!(" and {} more", v.len() - n));
    }
    s
}

/// Non-exact equality relations declared on fields: proofs compare exactly, which is sound
/// (never weaker than the declared relation) but must not pass silently (CL-FR-08).
fn equality_relations(t: &Ty) -> Vec<(String, String)> {
    fn go(t: &Ty, p: &str, out: &mut Vec<(String, String)>) {
        match t {
            Ty::Record { fields, .. } => {
                for f in fields {
                    let q = join(p, &f.name);
                    if let Some(e) = &f.annotations.equality
                        && e != "exact"
                    {
                        out.push((q.clone(), e.clone()));
                    }
                    go(&f.ty, &q, out);
                }
            }
            Ty::Vector { item, .. } => go(item, &format!("{p}[]"), out),
            Ty::Nullable { of } => go(of, p, out),
            Ty::TaggedUnion { cases, .. } => {
                for c in cases {
                    go(&c.ty, &format!("{p}<{}>", c.tag), out);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    go(t, "", &mut out);
    out
}

/// Type-check a mapping and produce the canonical IR. IR is `None` when there are errors.
/// Uses the default mapping limits; see [`compile_with`] for an approved override.
pub fn compile(inp: &CompileInput) -> (Option<TransformIr>, Vec<Diagnostic>) {
    compile_with(inp, &crate::limits::Limits::for_mappings())
}

/// [`compile`] with explicit limits. A typed-node budget above the default is an approved
/// override (CL-NFR-02): it is recorded in the IR assumptions, so it reaches every report and
/// the IR digest.
pub fn compile_with(
    inp: &CompileInput,
    limits: &crate::limits::Limits,
) -> (Option<TransformIr>, Vec<Diagnostic>) {
    let spec = inp.spec;
    let mut diags = vec![];
    let mut src = match inp.source.resolve_entity(spec.source.entity()) {
        Ok(t) => t,
        Err(m) => return (None, vec![Diagnostic::error("SCHEMA_ENTITY", "/source", m)]),
    };
    let mut tgt = match inp.target.resolve_entity(spec.target.entity()) {
        Ok(t) => t,
        Err(m) => return (None, vec![Diagnostic::error("SCHEMA_ENTITY", "/target", m)]),
    };
    for (side, t) in [("source", &src), ("target", &tgt)] {
        // A type the runtime cannot honour (malformed union, pattern outside the certified
        // regex subset) is refused, never given an approximate meaning.
        for (p, m) in t.structure_errors() {
            diags.push(Diagnostic::error(
                "SCHEMA_TYPE_INVALID",
                format!("/{side}/{p}"),
                m,
            ));
        }
        let n = type_nodes(t);
        if n > limits.max_type_nodes {
            diags.push(Diagnostic::error(
                "LIMIT_TYPE_NODES",
                format!("/{side}"),
                format!(
                    "the resolved {side} type has {n} type nodes; limit {} (larger limits need an approved profile)",
                    limits.max_type_nodes
                ),
            ));
        }
    }
    if has_errors(&diags) {
        return (None, diags);
    }
    // Reviewed annotations that could not be applied (stale, unreviewed, unsupported) would
    // silently drop approved semantics (PII, units): the mapping is not checked without them.
    for (side, s) in [("source", inp.source), ("target", inp.target)] {
        let bad: BTreeSet<&str> = s
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error && d.code.starts_with("ANNOTATION"))
            .map(|d| d.code.as_str())
            .collect();
        if !bad.is_empty() {
            diags.push(Diagnostic::error(
                "SCHEMA_ANNOTATIONS_INVALID",
                format!("/{side}"),
                format!(
                    "the reviewed annotations of the {side} schema could not be applied ({}); the mapping is not checked against stale or unreviewed semantics",
                    bad.into_iter().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    for (p, r) in src.opaque_parts() {
        diags.push(Diagnostic::warning(
            "SCHEMA_OPAQUE",
            format!("/source/{p}"),
            format!("unsupported source construct retained: {r}"),
        ));
    }
    for (p, r) in tgt.opaque_parts() {
        diags.push(Diagnostic::warning(
            "SCHEMA_OPAQUE",
            format!("/target/{p}"),
            format!("unsupported target construct retained: {r}"),
        ));
    }
    for (side, t) in [("source", &src), ("target", &tgt)] {
        for (p, e) in equality_relations(t) {
            diags.push(Diagnostic::warning(
                "SCHEMA_EQUALITY_IGNORED",
                format!("/{side}/{p}"),
                format!("the declared equality relation '{e}' is not certified; proofs and the runtime compare exactly"),
            ));
        }
    }
    let mut assumptions = apply_domain(&mut src, &spec.domain, "/domain", &mut diags);
    let tas = apply_domain(&mut tgt, &spec.target_domain, "/targetDomain", &mut diags);
    assumptions.extend(tas.into_iter().map(|a| format!("target {a}")));
    let base = crate::limits::Limits::for_mappings();
    for (key, got, default) in [
        ("maxExprNodes", limits.max_expr_nodes, base.max_expr_nodes),
        ("maxTypeNodes", limits.max_type_nodes, base.max_type_nodes),
    ] {
        if got > default {
            assumptions.push(format!(
                "approved limits override: {key} {got} (default {default})"
            ));
        }
    }
    for (side, t) in [("source", &src), ("target", &tgt)] {
        let (ints, decs) = narrowed_numbers(t);
        if !ints.is_empty() {
            assumptions.push(format!(
                "{side} integers without declared bounds ({}) are limited to the signed 64-bit range [{}, {}]",
                some_names(&ints, 20),
                i64::MIN,
                i64::MAX
            ));
        }
        for (p, prec) in decs {
            assumptions.push(format!(
                "{side} decimal {p} (precision {prec}) is limited to 18 significant digits"
            ));
        }
    }
    // Tagged with the side, so the verifier can tell which obligations they undermine.
    // Retained structure that is not part of the payload (OData navigation properties) does
    // not restrict values: it is listed, but not as an unmodeled constraint.
    for (side, u) in inp
        .source
        .unsupported
        .iter()
        .map(|u| ("source", u))
        .chain(inp.target.unsupported.iter().map(|u| ("target", u)))
    {
        if NON_VALUE_STRUCTURE.contains(&u.keyword.as_str()) {
            assumptions.push(format!(
                "{side} structure '{}' at {} ({}) is outside the payload and not checked",
                u.keyword, u.path, u.reason
            ));
        } else {
            assumptions.push(format!(
                "{side} unmodeled constraint '{}' at {} ({}) is over-approximated in proofs",
                u.keyword, u.path, u.reason
            ));
        }
    }

    // Values that the source schema accepts and the source type has no place for: the proofs do
    // not speak about them, so every report says so. The runtime refuses them.
    for d in &inp.source.diagnostics {
        if [crate::schema::TYPE_ASSUMED, crate::schema::RECORD_NULLABLE].contains(&d.code.as_str())
        {
            assumptions.push(format!("source schema at '{}': {}", d.path, d.message));
        }
    }

    // Constructs that only make sense in some modes (CL-FR-16, CL-FR-17, spec 8.1: a lossy
    // transform is never called reversible). An inverse outside bijective/lens would be shipped
    // without any round-trip obligation; a complement outside lens would never be put back.
    let invertible = matches!(spec.mode, Mode::Bijective | Mode::Lens);
    if spec.inverse.is_some() && !invertible {
        diags.push(Diagnostic::error(
            "DSL_INVERSE_MODE",
            "/inverse",
            format!(
                "an inverse is only allowed in bijective or lens mode; a {} mapping is not reversible and its inverse would never be verified",
                mode_name(spec.mode)
            ),
        ));
    }
    if spec.complement.is_some() && spec.mode != Mode::Lens {
        diags.push(Diagnostic::error(
            "DSL_COMPLEMENT_MODE",
            "/complement",
            format!(
                "a retained complement is only allowed in lens mode, not in {}",
                mode_name(spec.mode)
            ),
        ));
    }

    // Open records (CL-FR-07): undeclared properties are accepted by the runtime guard and
    // dropped, and proofs model declared fields only. Reversible modes cannot claim round
    // trips over them; explicit-loss mode reports the dropped data.
    match spec.mode {
        Mode::Bijective | Mode::Lens => {
            for (side, t, dom) in [("source", &src, "domain"), ("target", &tgt, "targetDomain")] {
                for (p, key) in open_records(t) {
                    let fix = match key {
                        Some(k) => format!(
                            "close it in the schema (additionalProperties: false) or with an approved domain rule `{dom}: {{{k}: {{closed: true}}}}`, which the runtime guard enforces"
                        ),
                        None => "close it in the schema (additionalProperties: false)".into(),
                    };
                    diags.push(Diagnostic::error(
                        "POLICY_OPEN_RECORD",
                        format!("/{side}"),
                        format!(
                            "{side} record '{p}' is open: undeclared properties would be dropped, so {} laws cannot hold for them; {fix}",
                            mode_name(spec.mode)
                        ),
                    ));
                }
            }
        }
        Mode::ExplicitLoss => {
            let allowed = &spec.loss_policy.allow;
            let covered = |p: &str| {
                allowed.iter().any(|a| {
                    p == a || p.starts_with(&format!("{a}.")) || p.starts_with(&format!("{a}["))
                })
            };
            let open: Vec<String> = open_records(&src)
                .into_iter()
                .map(|(p, _)| p)
                .filter(|p| !covered(p))
                .collect();
            if !open.is_empty() {
                diags.push(Diagnostic::warning(
                    "POLICY_OPEN_RECORD",
                    "/source",
                    format!(
                        "source records {open:?} are open: undeclared properties are dropped and not covered by the loss contract; close them (schema or `domain: {{<path>: {{closed: true}}}}`) to reject such input instead"
                    ),
                ));
                assumptions.push(format!(
                    "undeclared properties of open source records ({}) are dropped: only declared fields are preserved",
                    some_names(&open, 20)
                ));
            }
        }
        Mode::PreserveSelected => {}
    }

    // Complement / lens policy (deny by default).
    let mut complement_ir = None;
    if spec.mode == Mode::Lens {
        if spec.loss_policy.complement != ComplementMode::Enabled {
            diags.push(Diagnostic::error(
                "POLICY_COMPLEMENT_DISABLED",
                "/lossPolicy/complement",
                "complement storage is disabled by the loss policy (deny by default)",
            ));
        }
        match &spec.complement {
            None => diags.push(Diagnostic::error(
                "DSL_COMPLEMENT_REQUIRED",
                "/complement",
                "lens mode requires an approved complement declaration",
            )),
            Some(c) => {
                let mut fs = vec![];
                let mut paths = vec![];
                let mut sensitive = vec![];
                for p in &c.fields {
                    let pp = path_of(p);
                    if pp.len() != 1 {
                        diags.push(Diagnostic::error(
                            "DSL_COMPLEMENT_PATH",
                            "/complement/fields",
                            "complement fields must be top-level source fields",
                        ));
                        continue;
                    }
                    match src.field_at(&pp) {
                        None => diags.push(Diagnostic::error(
                            "TYPE_UNKNOWN_FIELD",
                            "/complement/fields",
                            format!("unknown complement field '{p}'"),
                        )),
                        Some(f) => {
                            // The whole value is retained, nested records and vectors included,
                            // so a PII classification anywhere below the field counts.
                            for q in pii_paths(f, p) {
                                if !c.allow_sensitive {
                                    diags.push(Diagnostic::error(
                                        "POLICY_COMPLEMENT_PII",
                                        "/complement/fields",
                                        format!("'{q}' is classified PII; retaining it requires explicit allowSensitive approval"),
                                    ));
                                }
                                sensitive.push(q);
                            }
                            fs.push(f.clone());
                            paths.push(pp);
                        }
                    }
                }
                let key = c.key.as_ref().map(|k| path_of(k));
                match &key {
                    None => diags.push(Diagnostic::error(
                        "DSL_COMPLEMENT_KEY_REQUIRED",
                        "/complement",
                        "a lens complement must declare `key`, the source path of the entity identity the snapshot is bound to (spec 8.4)",
                    )),
                    Some(k) if src.field_at(k).is_none() => diags.push(Diagnostic::error(
                        "TYPE_UNKNOWN_FIELD",
                        "/complement/key",
                        "unknown complement key",
                    )),
                    Some(k) if path_optional(&src, k) => diags.push(Diagnostic::warning(
                        "COMPLEMENT_KEY_OPTIONAL",
                        "/complement/key",
                        "the complement key may be missing or null; such snapshots are bound to no entity",
                    )),
                    Some(_) => {}
                }
                if c.ttl_seconds.is_none() {
                    diags.push(Diagnostic::warning(
                        "COMPLEMENT_NO_TTL",
                        "/complement",
                        "no ttlSeconds: retained snapshots are kept until the caller deletes them (retention risk); a deleted snapshot makes put unavailable",
                    ));
                }
                let names: Vec<String> = paths.iter().map(|p| p.join(".")).collect();
                let ttl = match c.ttl_seconds {
                    Some(t) => format!("TTL {t}s"),
                    None => "no TTL".into(),
                };
                assumptions.push(format!(
                    "complement retains [{}] keyed by {}, {ttl}; an expired or deleted snapshot makes put unavailable",
                    names.join(", "),
                    c.key.as_deref().unwrap_or("<none>")
                ));
                if !sensitive.is_empty() && c.allow_sensitive {
                    assumptions.push(format!(
                        "complement retains PII at [{}] (allowSensitive approved)",
                        sensitive.join(", ")
                    ));
                }
                complement_ir = Some(ComplementIr {
                    fields: paths,
                    key,
                    ttl_seconds: c.ttl_seconds,
                    ty: Ty::Record {
                        fields: fs,
                        closed: true,
                    },
                    sensitive,
                });
            }
        }
    }

    let mut ck = Checker::new(&src, None);
    let outputs = ck.check_outputs(&spec.mapping, &tgt, "/mapping");
    diags.append(&mut ck.diags);

    // Preserved projection by mode.
    let Ty::Record {
        fields: sfields, ..
    } = &src
    else {
        diags.push(Diagnostic::error(
            "TYPE_SOURCE",
            "/source",
            "source entity must be a record",
        ));
        return (None, diags);
    };
    let mut preserve: BTreeMap<String, PreserveIr> = BTreeMap::new();
    let exact = |name: &str| PreserveIr {
        path: vec![name.to_string()],
        equiv: None,
        tolerance: None,
    };
    match spec.mode {
        Mode::Bijective => {
            for f in sfields {
                preserve.insert(f.name.clone(), exact(&f.name));
            }
        }
        Mode::ExplicitLoss => {
            for f in sfields {
                if !spec.loss_policy.allow.contains(&f.name) {
                    preserve.insert(f.name.clone(), exact(&f.name));
                }
            }
        }
        _ => {}
    }
    for a in &spec.loss_policy.allow {
        if src.field_at(&path_of(a)).is_none() {
            diags.push(Diagnostic::error(
                "TYPE_UNKNOWN_FIELD",
                "/lossPolicy/allow",
                format!("unknown field '{a}'"),
            ));
        }
        if spec.loss_policy.prohibited.contains(a) {
            diags.push(Diagnostic::error(
                "POLICY_CONFLICT",
                "/lossPolicy",
                format!("'{a}' is both allowed and prohibited to lose"),
            ));
        }
    }
    for p in spec.loss_policy.severity.keys() {
        if !spec.loss_policy.allow.contains(p) && !spec.loss_policy.prohibited.contains(p) {
            diags.push(Diagnostic::error(
                "DSL_SEVERITY",
                format!("/lossPolicy/severity/{p}"),
                format!(
                    "severity given for '{p}', which is neither an allowed nor a prohibited loss"
                ),
            ));
        }
    }
    for (i, item) in spec.preserve.iter().enumerate() {
        let p = item.spec();
        let at = format!("/preserve/{i}");
        let pp = path_of(&p.path);
        let Some(f) = src.field_at(&pp) else {
            diags.push(Diagnostic::error(
                "TYPE_UNKNOWN_FIELD",
                at,
                format!("unknown preserved field '{}'", p.path),
            ));
            continue;
        };
        let mut tol = None;
        if let Some(t) = &p.tolerance {
            match (parse_decimal(t), f.ty.is_numeric()) {
                (Ok((u, s)), true) if u >= 0 => tol = Some((u, s)),
                _ => diags.push(Diagnostic::error(
                    "DSL_TOLERANCE",
                    &at,
                    "tolerance must be a non-negative decimal on a numeric field",
                )),
            }
        }
        if let Some(classes) = &p.equiv {
            match &f.ty {
                Ty::Enum { values } => {
                    let mut seen = BTreeSet::new();
                    for c in classes {
                        for v in c {
                            if !values.contains(v) {
                                diags.push(Diagnostic::error(
                                    "DSL_EQUIV",
                                    &at,
                                    format!("'{v}' is not a value of the enum"),
                                ));
                            }
                            if !seen.insert(v.clone()) {
                                diags.push(Diagnostic::error(
                                    "DSL_EQUIV",
                                    &at,
                                    format!("'{v}' appears in two classes"),
                                ));
                            }
                        }
                    }
                }
                _ => diags.push(Diagnostic::error(
                    "DSL_EQUIV",
                    &at,
                    "equivalence classes apply to enum fields",
                )),
            }
        }
        if spec.loss_policy.prohibited.contains(&p.path)
            && (p.equiv.is_some() || p.tolerance.is_some())
        {
            diags.push(Diagnostic::error(
                "POLICY_CONFLICT",
                &at,
                "a prohibited loss cannot be weakened by an equivalence or tolerance",
            ));
        }
        preserve.insert(
            p.path.clone(),
            PreserveIr {
                path: pp,
                equiv: p.equiv.clone(),
                tolerance: tol,
            },
        );
    }
    for p in &spec.loss_policy.prohibited {
        let pp = path_of(p);
        if src.field_at(&pp).is_none() {
            diags.push(Diagnostic::error(
                "TYPE_UNKNOWN_FIELD",
                "/lossPolicy/prohibited",
                format!("unknown field '{p}'"),
            ));
            continue;
        }
        preserve.entry(p.clone()).or_insert(PreserveIr {
            path: pp,
            equiv: None,
            tolerance: None,
        });
    }
    // Unmodelled (opaque) source data is never materialized at runtime nor encoded in proofs,
    // so a collision/round-trip obligation over it would be vacuous (§8.2: an unmodelled
    // business field is not provable). Refuse to promise its preservation.
    for (name, p) in &preserve {
        let opaque = src
            .field_at(&p.path)
            .map(|f| f.ty.opaque_parts())
            .unwrap_or_default();
        if let Some((sub, reason)) = opaque.first() {
            let what = if sub.is_empty() {
                name.clone()
            } else {
                format!("{name}.{sub}")
            };
            diags.push(Diagnostic::error(
                "POLICY_OPAQUE_FIELD",
                "/preserve",
                format!(
                    "'{what}' has an unsupported type ({reason}) and cannot be preserved, prohibited from loss or round-tripped; declare its loss (explicit_loss allow) or model the type"
                ),
            ));
        }
    }
    if spec.mode == Mode::Lens {
        for (p, reason) in src.opaque_parts() {
            diags.push(Diagnostic::error(
                "POLICY_OPAQUE_FIELD",
                format!("/source/{p}"),
                format!("lens put cannot reconstruct unsupported source data at '{p}' ({reason})"),
            ));
        }
    }
    if spec.mode == Mode::PreserveSelected && preserve.is_empty() {
        diags.push(Diagnostic::warning(
            "POLICY_NOTHING_PRESERVED",
            "/preserve",
            "no preserved projection declared; collision obligations are not applicable",
        ));
    }
    loss_contract(spec, &mut assumptions, &mut diags);

    // Inverse: provided, or synthesized from reversible constructors only (CL-FR-16). A
    // synthesized inverse is never attempted over a mapping that already failed to type-check.
    let mut inverse = None;
    let mut inverse_origin = None;
    let mut inverse_unavailable = vec![];
    let comp_ty = complement_ir.as_ref().map(|c| c.ty.clone());
    match &spec.inverse {
        Some(m) if invertible => {
            let mut ck = Checker::new(&tgt, comp_ty.as_ref());
            let outs = ck.check_outputs(m, &src, "/inverse");
            diags.append(&mut ck.diags);
            inverse = Some(outs);
            inverse_origin = Some("provided".to_string());
        }
        None if invertible && !has_errors(&diags) => {
            let comp_fields: Vec<String> = complement_ir
                .as_ref()
                .map(|c| c.fields.iter().map(|p| p.join(".")).collect())
                .unwrap_or_default();
            let (m, missing) = crate::inverse::synthesize(&spec.mapping, &src, &tgt, &comp_fields);
            if missing.is_empty() {
                let mut ck = Checker::new(&tgt, comp_ty.as_ref());
                let outs = ck.check_outputs(&m, &src, "/inverse");
                // The author wrote no inverse: a synthesized one that does not type-check means
                // "no inverse available", never an error at a location the author cannot see.
                let failed: BTreeSet<String> = ck
                    .diags
                    .iter()
                    .filter(|d| d.severity == Severity::Error)
                    .map(|d| {
                        d.path
                            .strip_prefix("/inverse/")
                            .and_then(|r| r.split('/').next())
                            .unwrap_or("<root>")
                            .to_string()
                    })
                    .collect();
                if failed.is_empty() {
                    diags.append(&mut ck.diags);
                    inverse = Some(outs);
                    inverse_origin = Some("synthesized".to_string());
                } else {
                    let first = ck
                        .diags
                        .iter()
                        .find(|d| d.severity == Severity::Error)
                        .map(|d| d.message.clone())
                        .unwrap_or_default();
                    inverse_unavailable = failed.into_iter().collect();
                    diags.push(Diagnostic::warning(
                        "INVERSE_UNAVAILABLE",
                        "/mapping",
                        format!(
                            "the synthesized inverse does not type-check for source fields {inverse_unavailable:?} ({first}); round-trip obligations are not applicable (collision obligations still apply)"
                        ),
                    ));
                }
            } else {
                inverse_unavailable = missing;
                diags.push(Diagnostic::warning(
                    "INVERSE_UNAVAILABLE",
                    "/mapping",
                    format!(
                        "no inverse can be synthesized for source fields {:?}; round-trip obligations are not applicable (collision obligations still apply)",
                        inverse_unavailable
                    ),
                ));
            }
        }
        _ => {}
    }
    // Declared invariants and preserved relations R(x, f(x)) (CL-FR-10, spec 8.1).
    let invariants = crate::invariant::compile_invariants(spec, &src, &tgt, &mut diags);

    if has_errors(&diags) {
        return (None, diags);
    }
    let all_nodes = outputs
        .iter()
        .chain(inverse.iter().flatten())
        .map(|o| &o.node)
        .chain(invariants.iter().map(|i| &i.node));
    for node in all_nodes {
        node.walk(&mut |x| {
            if let Op::Filter { loss } | Op::Fold { loss } | Op::Join { loss, .. } = &x.op {
                assumptions.push(format!("declared information loss at {}: {loss}", x.at));
            }
            if let Op::Plugin {
                plugin,
                operation,
                digest,
            } = &x.op
            {
                assumptions.push(format!(
                    "plugin operation {plugin}.{operation} ({digest}) at {} is not proved",
                    x.at
                ));
            }
        });
    }
    let ir = TransformIr {
        kind: crate::IR_VERSION.into(),
        semantics: crate::SEMANTICS_VERSION.into(),
        mode: spec.mode,
        spec_digest: spec.digest(),
        source_schema_digest: inp.source.digest(),
        target_schema_digest: inp.target.digest(),
        source: src,
        target: tgt,
        outputs,
        inverse,
        inverse_origin,
        inverse_unavailable,
        complement: complement_ir,
        preserve: preserve.into_values().collect(),
        assumptions,
        invariants,
    };
    (Some(ir), diags)
}

/// Approved weakenings of the comparison (CL-FR-18): equivalences, tolerances and allowed
/// losses enter the IR assumptions with their severity and provenance, so they reach every
/// report and the IR digest. The reviewer named in the text is self-declared; a weakening
/// without one is flagged (the binding control is approval of the revision by a reviewer).
fn loss_contract(spec: &MappingSpec, assumptions: &mut Vec<String>, diags: &mut Vec<Diagnostic>) {
    let lp = &spec.loss_policy;
    let reviewer = lp
        .reviewer
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    let prov = |rationale: Option<&str>| {
        let mut s = match reviewer {
            Some(r) => format!("reviewer {r}"),
            None => "no reviewer named".to_string(),
        };
        if let Some(r) = rationale.or(lp.rationale.as_deref()) {
            s.push_str(&format!("; rationale: {r}"));
        }
        s
    };
    let mut weakened = !spec.domain.is_empty()
        || !spec.target_domain.is_empty()
        || spec.complement.is_some()
        || !lp.allow.is_empty();
    for item in &spec.preserve {
        let p = item.spec();
        if let Some(classes) = &p.equiv {
            weakened = true;
            let cj = serde_json::to_value(classes).unwrap_or_default();
            assumptions.push(format!(
                "approved equivalence on {}: {}; {}",
                p.path,
                crate::value::canonical_json(&cj),
                prov(p.rationale.as_deref())
            ));
        }
        if let Some(t) = &p.tolerance {
            weakened = true;
            assumptions.push(format!(
                "approved tolerance on {}: absolute difference up to {t}; {}",
                p.path,
                prov(p.rationale.as_deref())
            ));
        }
    }
    for a in &lp.allow {
        let sev = lp
            .severity
            .get(a)
            .map(|s| format!(" (severity {})", s.name()))
            .unwrap_or_default();
        assumptions.push(format!("approved loss of {a}{sev}; {}", prov(None)));
    }
    if weakened && reviewer.is_none() {
        diags.push(Diagnostic::warning(
            "POLICY_REVIEWER_MISSING",
            "/lossPolicy",
            "domain rules, equivalences, tolerances, allowed losses or a retained complement weaken the contract, but lossPolicy names no reviewer; the revision must be approved by a reviewer who is not its author",
        ));
    }
}
