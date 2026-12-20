//! SMT-LIB2 encoding of the certified fragment (CL-FR-19, spec §8.2).
//!
//! Representation (normative, mirrors `contractlens_core::interp` exactly):
//! * every value is a *slot*: `pres` (not missing), `null`, and a payload;
//! * integers and decimal units are unbounded SMT `Int`s, every runtime overflow check
//!   (signed 64-bit, i128 for ratio intermediates) is encoded as an error condition;
//! * strings and enum values are `(id, len)` pairs: ids `0..K` are the literal table, free
//!   strings have ids `>= K`; only equality and length are observable (sound for the
//!   operations in the fragment);
//! * vectors are unrolled to the proof profile bound with an explicit length;
//! * a tagged union is its tag plus the fields of every case; only the fields of the active
//!   case are constrained, compared, validated or read (`match_tag`);
//! * every expression yields an `err` condition; lazy operators guard their branches.
//! Operations outside the fragment ([`RUNTIME_ONLY_OPS`], non-linear `mul`, regex patterns on
//! targets, opaque types) make the obligation UNKNOWN. An operation the encoder does not know
//! (for example one added to the IR later) is never treated as supported: it is UNKNOWN too.
use contractlens_core::decimal::{I64_MAX, I64_MIN, Rounding, pow10};
use contractlens_core::interp::has_decimal;
use contractlens_core::ir::{Node, Op};
use contractlens_core::schema::Ty;
use std::collections::BTreeMap;

/// Operations the encoder certifies (spec §8.2). Every other IR operation is runtime-only:
/// obligations that depend on it are UNKNOWN, with empirical results reported separately. This
/// is the single list the documentation (`docs/proof-scope.md`) and the repair hints follow.
pub const CERTIFIED_OPS: &[&str] = &[
    "field",
    "lit",
    "record",
    "vector",
    "map_enum",
    "if",
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "and",
    "or",
    "not",
    "is_missing",
    "is_null",
    "is_present",
    "coalesce",
    "add",
    "sub",
    "mul (by a literal)",
    "neg",
    "exact_minor_units",
    "from_minor_units",
    "rescale",
    "scale_ratio",
    "cast_exact",
    "len",
    "index",
    "vmap",
    "get",
    "item",
    "complement",
    "lookup",
    "match_tag",
    "tagged",
];

/// Operations the interpreter runs but the encoder does not certify (always UNKNOWN).
pub const RUNTIME_ONLY_OPS: &[&str] = &[
    "concat",
    "parse_int",
    "to_string",
    "ts_date",
    "join",
    "split",
    "filter",
    "fold",
    "acc",
    "mul (two variables)",
    "plugin",
];

/// Largest SMT-LIB text sent to the solver. A larger encoding is UNKNOWN ("encoding exceeds
/// size cap") instead of a query that could exhaust the solver or the worker (CL-NFR-13).
pub const MAX_SMT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Unsupported {
    pub at: String,
    pub reason: String,
}

pub type R<T> = Result<T, Unsupported>;

fn unsup<T>(at: &str, reason: impl Into<String>) -> R<T> {
    Err(Unsupported {
        at: at.into(),
        reason: reason.into(),
    })
}

#[derive(Clone, Debug)]
pub enum Sv {
    B(String),
    N {
        t: String,
        scale: u32,
    },
    S {
        id: String,
        len: String,
    },
    Rec(BTreeMap<String, Slot>),
    Vec {
        len: String,
        items: Vec<Slot>,
    },
    /// Tagged-union value: `id` is the string id of the tag; `cases` holds the fields of each
    /// case (discriminator excluded), meaningful only when `id` is that case's tag.
    Union {
        disc: String,
        id: String,
        cases: Vec<UnionSv>,
    },
}

#[derive(Clone, Debug)]
pub struct UnionSv {
    pub tag: String,
    /// String id of `tag`.
    pub tid: String,
    pub fields: BTreeMap<String, Slot>,
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub pres: String,
    pub null: String,
    pub v: Sv,
}

pub struct Res {
    pub slot: Slot,
    pub err: String,
}

// ---------- term helpers ----------
pub fn and(v: &[String]) -> String {
    let v: Vec<&String> = v.iter().filter(|x| x.as_str() != "true").collect();
    if v.iter().any(|x| x.as_str() == "false") {
        return "false".into();
    }
    match v.len() {
        0 => "true".into(),
        1 => v[0].clone(),
        _ => format!(
            "(and {})",
            v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")
        ),
    }
}
pub fn or(v: &[String]) -> String {
    let v: Vec<&String> = v.iter().filter(|x| x.as_str() != "false").collect();
    if v.iter().any(|x| x.as_str() == "true") {
        return "true".into();
    }
    match v.len() {
        0 => "false".into(),
        1 => v[0].clone(),
        _ => format!(
            "(or {})",
            v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")
        ),
    }
}
pub fn not(a: &str) -> String {
    match a {
        "true" => "false".into(),
        "false" => "true".into(),
        _ => format!("(not {a})"),
    }
}
pub fn ite(c: &str, a: &str, b: &str) -> String {
    match c {
        "true" => a.into(),
        "false" => b.into(),
        _ if a == b => a.into(),
        _ => format!("(ite {c} {a} {b})"),
    }
}
pub fn eq(a: &str, b: &str) -> String {
    if a == b {
        "true".into()
    } else {
        format!("(= {a} {b})")
    }
}
pub fn imp(a: &str, b: &str) -> String {
    match (a, b) {
        ("false", _) | (_, "true") => "true".into(),
        ("true", _) => b.into(),
        _ => format!("(=> {a} {b})"),
    }
}
pub fn int(v: i128) -> String {
    if v < 0 {
        format!("(- {})", v.unsigned_abs())
    } else {
        v.to_string()
    }
}
fn mulc(t: &str, k: i128) -> String {
    if k == 1 {
        t.into()
    } else {
        format!("(* {t} {})", int(k))
    }
}
fn in_range(t: &str, lo: i128, hi: i128) -> String {
    format!("(and (<= {} {t}) (<= {t} {}))", int(lo), int(hi))
}
fn out_i64(t: &str) -> String {
    not(&in_range(t, I64_MIN, I64_MAX))
}

/// Mirror of `decimal::div_round` for a positive constant divisor.
fn div_round(n: &str, d: i128, mode: Rounding) -> (String, String) {
    let q = format!("(div {n} {})", int(d));
    let r = format!("(mod {n} {})", int(d));
    let inexact = format!("(not (= {r} 0))");
    let up1 = format!("(+ {q} 1)");
    let twice = format!("(* 2 {r})");
    let gt = format!("(> {twice} {})", int(d));
    let lt = format!("(< {twice} {})", int(d));
    let nonneg = format!("(>= {n} 0)");
    let val = match mode {
        Rounding::Exact | Rounding::Floor => q.clone(),
        Rounding::Ceiling => ite(&inexact, &up1, &q),
        Rounding::Down => ite(&nonneg, &q, &ite(&inexact, &up1, &q)),
        Rounding::Up => ite(&nonneg, &ite(&inexact, &up1, &q), &q),
        Rounding::HalfUp => ite(&gt, &up1, &ite(&lt, &q, &ite(&nonneg, &up1, &q))),
        Rounding::HalfDown => ite(&gt, &up1, &ite(&lt, &q, &ite(&nonneg, &q, &up1))),
        Rounding::HalfEven => ite(
            &gt,
            &up1,
            &ite(&lt, &q, &ite(&format!("(= (mod {q} 2) 0)"), &q, &up1)),
        ),
    };
    let err = if mode == Rounding::Exact {
        inexact
    } else {
        "false".into()
    };
    (val, err)
}

// ---------- string table ----------
#[derive(Clone, Debug, Default)]
pub struct StrTable {
    pub lits: Vec<String>,
}

impl StrTable {
    pub fn id(&self, s: &str) -> Option<usize> {
        self.lits.iter().position(|x| x == s)
    }
    pub fn k(&self) -> usize {
        self.lits.len()
    }
    fn add(&mut self, s: &str) {
        if self.id(s).is_none() {
            self.lits.push(s.to_string());
        }
    }
    pub fn collect_ty(&mut self, t: &Ty) {
        match t {
            Ty::Enum { values } => values.iter().for_each(|v| self.add(v)),
            Ty::Record { fields, .. } => fields.iter().for_each(|f| self.collect_ty(&f.ty)),
            Ty::Vector { item, .. } => self.collect_ty(item),
            Ty::Nullable { of } => self.collect_ty(of),
            Ty::TaggedUnion { cases, .. } => cases.iter().for_each(|c| {
                self.add(&c.tag);
                self.collect_ty(&c.ty);
            }),
            _ => {}
        }
    }
    pub fn collect_node(&mut self, n: &Node) {
        n.walk(&mut |x| match &x.op {
            Op::Lit {
                value: serde_json::Value::String(s),
            } => self.add(s),
            Op::MapEnum { cases, default } => {
                for (a, b) in cases {
                    self.add(a);
                    self.add(b);
                }
                if let Some(d) = default {
                    self.add(d);
                }
            }
            Op::CastExact { to } => self.collect_ty(to),
            _ => {}
        });
        n.walk(&mut |x| self.collect_ty(&x.ty));
    }
    pub fn new() -> Self {
        let mut s = StrTable::default();
        s.add("");
        s
    }
}

/// Length of the canonical RFC 3339 UTC timestamps produced by the witness decoder.
pub const TS_LEN: usize = 20;
/// Longest RFC 3339 timestamp the runtime accepts: `YYYY-MM-DDTHH:MM:SS.fffffffff+hh:mm`.
pub const TS_MAX_LEN: usize = 35;

/// Lengths of the RFC 3339 timestamps with at most `precision` fraction digits: 19 characters
/// of date and time, `.` and the digits when there is a fraction, then `Z` or `+hh:mm`.
pub fn ts_lengths(precision: Option<u32>) -> Vec<usize> {
    let mut v: Vec<usize> = (0..=precision.unwrap_or(9).min(9) as usize)
        .flat_map(|f| {
            let stem = TS_LEN - 1 + if f == 0 { 0 } else { f + 1 };
            [stem + 1, stem + 6]
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The value type of a vector item type and whether the item may be null.
pub fn item_ty(t: &Ty) -> (&Ty, bool) {
    match t {
        Ty::Nullable { of } => (item_ty(of).0, true),
        t => (t, false),
    }
}

#[derive(Clone, Debug)]
pub struct VarInfo {
    pub name: String,
    pub bool_sort: bool,
}

/// Proof profile bounds (CL-NFR-03).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub max_vector_items: u32,
    pub timeout_ms: u64,
    pub memory_mb: u64,
    pub max_obligations: usize,
    pub total_budget_ms: u64,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            max_vector_items: 8,
            timeout_ms: 60_000,
            memory_mb: 1024,
            max_obligations: 100,
            total_budget_ms: 30 * 60 * 1000,
        }
    }
}

pub struct Smt {
    decls: Vec<String>,
    asserts: Vec<String>,
    n: usize,
    pub inputs: Vec<VarInfo>,
    pub strings: StrTable,
    pub profile: Profile,
    /// Narrowings of the domain made by the proof profile (reported as proof scope).
    pub narrowed: Vec<String>,
    /// Over-approximations of the domain (sound for PROVED; witnesses are re-validated).
    pub over_approx: Vec<String>,
    /// Opaque parts of a declared type that a validity check skipped, exactly as the runtime
    /// guard does. An obligation that claims validity against such a type is UNKNOWN.
    pub unchecked: Vec<String>,
}

pub struct Env<'a> {
    pub input: &'a Slot,
    pub complement: Option<&'a Slot>,
    pub items: Vec<Slot>,
}

impl Smt {
    pub fn new(strings: StrTable, profile: Profile) -> Self {
        Smt {
            decls: vec![],
            asserts: vec![],
            n: 0,
            inputs: vec![],
            strings,
            profile,
            narrowed: vec![],
            over_approx: vec![],
            unchecked: vec![],
        }
    }

    pub fn assert(&mut self, t: String) {
        if t != "true" {
            self.asserts.push(t);
        }
    }

    pub fn text(&self) -> String {
        let mut s = String::from("; ContractLens SMT encoding ");
        s.push_str(contractlens_core::SEMANTICS_VERSION);
        s.push('\n');
        // String length is a function of the string id: equal ids are equal strings.
        s.push_str("(declare-fun slen (Int) Int)\n");
        for (i, l) in self.strings.lits.iter().enumerate() {
            s.push_str(&format!("(assert (= (slen {i}) {}))\n", l.chars().count()));
        }
        for d in &self.decls {
            s.push_str(d);
            s.push('\n');
        }
        for a in &self.asserts {
            s.push_str("(assert ");
            s.push_str(a);
            s.push_str(")\n");
        }
        s
    }

    fn fresh(&mut self, sort: &str, input: bool) -> String {
        let name = format!("{}{}", if input { "v" } else { "t" }, self.n);
        self.n += 1;
        self.decls.push(format!("(declare-const {name} {sort})"));
        if input {
            self.inputs.push(VarInfo {
                name: name.clone(),
                bool_sort: sort == "Bool",
            });
        }
        name
    }

    /// Name a non-atomic term to keep formulas linear in size.
    fn share(&mut self, t: String, sort: &str) -> String {
        let atomic = !t.starts_with('(') || t.starts_with("(- ") && !t[3..].contains(' ');
        if atomic {
            return t;
        }
        let c = self.fresh(sort, false);
        self.asserts.push(format!("(= {c} {t})"));
        c
    }
    fn sb(&mut self, t: String) -> String {
        self.share(t, "Bool")
    }
    fn si(&mut self, t: String) -> String {
        self.share(t, "Int")
    }

    fn lit_str(&self, s: &str) -> Sv {
        let id = self.strings.id(s).expect("literal collected");
        Sv::S {
            id: id.to_string(),
            len: s.chars().count().to_string(),
        }
    }

    // ----- declarations with domain constraints -----

    /// Declare a symbolic value of type `ty`; returns the slot and its domain condition.
    pub fn declare(
        &mut self,
        ty: &Ty,
        required: bool,
        nullable: bool,
        at: &str,
    ) -> R<(Slot, String)> {
        let pres = if required {
            "true".to_string()
        } else {
            self.fresh("Bool", true)
        };
        let null = if nullable {
            self.fresh("Bool", true)
        } else {
            "false".to_string()
        };
        let (v, dom) = self.declare_value(ty, at)?;
        let ok = and(&[pres.clone(), not(&null)]);
        let mut d = vec![imp(&ok, &dom)];
        if nullable {
            d.push(imp(&not(&pres), &not(&null)));
        }
        Ok((Slot { pres, null, v }, and(&d)))
    }

    fn declare_value(&mut self, ty: &Ty, at: &str) -> R<(Sv, String)> {
        Ok(match ty {
            Ty::Bool => (Sv::B(self.fresh("Bool", true)), "true".into()),
            Ty::Int { min, max } => {
                let v = self.fresh("Int", true);
                let lo = min.map(|x| x as i128).unwrap_or(I64_MIN);
                let hi = max.map(|x| x as i128).unwrap_or(I64_MAX);
                let d = in_range(&v, lo, hi);
                (Sv::N { t: v, scale: 0 }, d)
            }
            t @ Ty::Decimal {
                scale,
                max_fraction_digits,
                ..
            } => {
                let v = self.fresh("Int", true);
                let (lo, hi) = t.decimal_unit_bounds().unwrap_or((I64_MIN, I64_MAX));
                let mut d = vec![in_range(&v, lo, hi)];
                if let Some(fd) = max_fraction_digits
                    && fd < scale
                {
                    d.push(format!(
                        "(= (mod {v} {}) 0)",
                        int(pow10(scale - fd).unwrap_or(1))
                    ));
                }
                (
                    Sv::N {
                        t: v,
                        scale: *scale,
                    },
                    and(&d),
                )
            }
            Ty::Enum { values } => {
                let id = self.fresh("Int", true);
                let len = format!("(slen {id})");
                let alts: Vec<String> = values
                    .iter()
                    .map(|x| {
                        eq(
                            &id,
                            &self.strings.id(x).expect("enum collected").to_string(),
                        )
                    })
                    .collect();
                (Sv::S { id, len }, or(&alts))
            }
            t @ (Ty::String { .. } | Ty::Identifier { .. } | Ty::Timestamp { .. } | Ty::Date) => {
                let id = self.fresh("Int", true);
                let len = format!("(slen {id})");
                let mut alts = vec![];
                for (i, l) in self.strings.lits.iter().enumerate() {
                    if t.check_string(l).is_ok() {
                        alts.push(eq(&id, &i.to_string()));
                    }
                }
                let k = self.strings.k() as i128;
                let free = match t {
                    Ty::String {
                        min_len,
                        max_len,
                        pattern,
                        format,
                        charset,
                    } => {
                        if pattern.is_some() || format.is_some() {
                            self.over_approx
                                .push(format!("{at}: string pattern/format is over-approximated"));
                        }
                        if charset.is_some() {
                            self.over_approx
                                .push(format!("{at}: string charset is over-approximated"));
                        }
                        let lo = (*min_len as i128).max(1);
                        let mut c = vec![format!("(>= {id} {k})"), format!("(>= {len} {lo})")];
                        if let Some(m) = max_len {
                            c.push(format!("(<= {len} {m})"));
                        }
                        and(&c)
                    }
                    Ty::Identifier {
                        max_len, pattern, ..
                    } => {
                        if pattern.is_some() {
                            self.over_approx
                                .push(format!("{at}: identifier pattern is over-approximated"));
                        }
                        let mut c = vec![format!("(>= {id} {k})"), format!("(>= {len} 1)")];
                        if let Some(m) = max_len {
                            c.push(format!("(<= {len} {m})"));
                        }
                        and(&c)
                    }
                    Ty::Timestamp { precision, offset }
                        if precision.is_some() || !offset.is_required() =>
                    {
                        // As below, with the lengths of the declared profile; the offset
                        // policy and the contents are over-approximated.
                        self.over_approx.push(format!(
                            "{at}: timestamp contents and offset policy are over-approximated"
                        ));
                        let lens: Vec<String> = ts_lengths(*precision)
                            .iter()
                            .map(|l| eq(&len, &l.to_string()))
                            .collect();
                        and(&[format!("(>= {id} {k})"), or(&lens)])
                    }
                    Ty::Timestamp { .. } => {
                        // Every RFC 3339 form accepted by the runtime (fraction of 1..9 digits,
                        // `Z` or a `+hh:mm` offset) has a length in TS_LEN..=TS_MAX_LEN other
                        // than TS_LEN + 1. Only the length of a free timestamp is observable;
                        // its contents are over-approximated (sound for PROVED, witnesses are
                        // re-validated by the interpreter).
                        self.over_approx.push(format!(
                            "{at}: timestamp contents are over-approximated (any legal length {TS_LEN}..{TS_MAX_LEN})"
                        ));
                        and(&[
                            format!("(>= {id} {k})"),
                            in_range(&len, TS_LEN as i128, TS_MAX_LEN as i128),
                            format!("(not (= {len} {}))", TS_LEN + 1),
                        ])
                    }
                    _ => and(&[format!("(>= {id} {k})"), format!("(= {len} 10)")]),
                };
                alts.push(free);
                (Sv::S { id, len }, or(&alts))
            }
            Ty::Record { fields, .. } => {
                let mut m = BTreeMap::new();
                let mut d = vec![];
                for f in fields {
                    if let Ty::Opaque { .. } = f.ty {
                        continue; // never materialized at runtime
                    }
                    let (s, fd) =
                        self.declare(&f.ty, f.required, f.nullable, &format!("{at}.{}", f.name))?;
                    m.insert(f.name.clone(), s);
                    d.push(fd);
                }
                (Sv::Rec(m), and(&d))
            }
            Ty::Vector {
                item,
                min_len,
                max_len,
                unique,
            } => {
                let bound = self.profile.max_vector_items;
                let cap = match max_len {
                    Some(m) if *m <= bound => *m,
                    _ => {
                        self.narrowed.push(format!(
                            "{at}: vector length bounded to {bound} items by the proof profile"
                        ));
                        bound
                    }
                };
                if *min_len > cap {
                    return unsup(at, "vector minimum length exceeds the proof profile bound");
                }
                let len = self.fresh("Int", true);
                let mut d = vec![in_range(&len, *min_len as i128, cap as i128)];
                let mut items = vec![];
                let (item, nullable) = item_ty(item);
                for i in 0..cap {
                    let null = if nullable {
                        self.fresh("Bool", true)
                    } else {
                        "false".to_string()
                    };
                    let (v, vd) = self.declare_value(item, &format!("{at}[{i}]"))?;
                    let live = and(&[format!("(< {i} {len})"), not(&null)]);
                    d.push(imp(&live, &vd));
                    items.push(Slot {
                        pres: "true".into(),
                        null,
                        v,
                    });
                }
                if *unique {
                    for i in 0..items.len() {
                        for k in i + 1..items.len() {
                            let e = self.eq_slot(&items[i], &items[k]);
                            d.push(imp(&format!("(< {k} {len})"), &not(&e)));
                        }
                    }
                }
                (Sv::Vec { len, items }, and(&d))
            }
            Ty::TaggedUnion {
                discriminator,
                cases,
            } => {
                let id = self.fresh("Int", true);
                let mut tags = vec![];
                let mut d = vec![];
                let mut out = vec![];
                for c in cases {
                    let Ty::Record { .. } = &c.ty else {
                        return unsup(
                            at,
                            format!("union case '{}' has an unsupported type", c.tag),
                        );
                    };
                    let tid = self.strings.id(&c.tag).expect("tag collected").to_string();
                    let on = eq(&id, &tid);
                    let (v, vd) = self.declare_value(&c.ty, &format!("{at}<{}>", c.tag))?;
                    let Sv::Rec(fields) = v else {
                        return unsup(at, "union case is not a record");
                    };
                    d.push(imp(&on, &vd));
                    tags.push(on);
                    out.push(UnionSv {
                        tag: c.tag.clone(),
                        tid,
                        fields,
                    });
                }
                d.push(or(&tags));
                (
                    Sv::Union {
                        disc: discriminator.clone(),
                        id,
                        cases: out,
                    },
                    and(&d),
                )
            }
            Ty::Null | Ty::Nullable { .. } => return unsup(at, "null-typed value"),
            Ty::Ref { .. } | Ty::Opaque { .. } => {
                return unsup(at, format!("unsupported type {}", ty.kind_name()));
            }
        })
    }

    // ----- tagged unions -----

    /// The record value of one union case, discriminator included (what the interpreter holds).
    fn case_rec(disc: &str, c: &UnionSv) -> Sv {
        let mut m = c.fields.clone();
        m.insert(
            disc.to_string(),
            Self::present(Sv::S {
                id: c.tid.clone(),
                len: c.tag.chars().count().to_string(),
            }),
        );
        Sv::Rec(m)
    }

    // ----- equality -----

    pub fn eq_v(&mut self, a: &Sv, b: &Sv) -> String {
        match (a, b) {
            (Sv::B(x), Sv::B(y)) => eq(x, y),
            (Sv::N { t: x, scale: sx }, Sv::N { t: y, scale: sy }) => {
                let s = (*sx).max(*sy);
                eq(
                    &mulc(x, pow10(s - sx).unwrap_or(1)),
                    &mulc(y, pow10(s - sy).unwrap_or(1)),
                )
            }
            (Sv::S { id: x, .. }, Sv::S { id: y, .. }) => eq(x, y),
            (Sv::Rec(x), Sv::Rec(y)) => {
                let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
                keys.sort();
                keys.dedup();
                let missing = Slot {
                    pres: "false".into(),
                    null: "false".into(),
                    v: Sv::B("false".into()),
                };
                let mut c = vec![];
                for k in keys {
                    let p = x.get(k).unwrap_or(&missing).clone();
                    let q = y.get(k).unwrap_or(&missing).clone();
                    c.push(self.eq_slot(&p, &q));
                }
                and(&c)
            }
            (Sv::Vec { len: lx, items: ix }, Sv::Vec { len: ly, items: iy }) => {
                let mut c = vec![eq(lx, ly)];
                let n = ix.len().max(iy.len());
                for i in 0..n {
                    match (ix.get(i), iy.get(i)) {
                        (Some(p), Some(q)) => {
                            let e = self.eq_slot(p, q);
                            c.push(imp(&format!("(< {i} {lx})"), &e));
                        }
                        _ => c.push(format!("(<= {lx} {i})")),
                    }
                }
                and(&c)
            }
            (
                Sv::Union {
                    disc: dx,
                    id: x,
                    cases: cx,
                },
                Sv::Union {
                    disc: dy,
                    id: y,
                    cases: cy,
                },
            ) if dx == dy => {
                // Equal tags, and equal fields of the active case. A tag only one side can have
                // never makes the tags equal, so its case needs no clause of its own.
                let mut c = vec![eq(x, y)];
                for p in cx {
                    let same = match cy.iter().find(|q| q.tag == p.tag) {
                        Some(q) => {
                            let (a, b) = (Sv::Rec(p.fields.clone()), Sv::Rec(q.fields.clone()));
                            self.eq_v(&a, &b)
                        }
                        None => "false".into(),
                    };
                    c.push(imp(&eq(x, &p.tid), &same));
                }
                and(&c)
            }
            // Otherwise compare the active case as the plain record the interpreter holds.
            (Sv::Union { disc, id, cases }, other) | (other, Sv::Union { disc, id, cases }) => {
                let mut c = vec![];
                for p in cases {
                    let e = self.eq_v(&Self::case_rec(disc, p), other);
                    c.push(imp(&eq(id, &p.tid), &e));
                }
                and(&c)
            }
            _ => "false".into(),
        }
    }

    pub fn eq_slot(&mut self, a: &Slot, b: &Slot) -> String {
        let ve = self.eq_v(&a.v, &b.v);
        let inner = and(&[eq(&a.null, &b.null), imp(&not(&a.null), &ve)]);
        let t = and(&[eq(&a.pres, &b.pres), imp(&a.pres, &inner)]);
        self.sb(t)
    }

    // ----- validity of a computed value against a declared type (target validity) -----

    pub fn valid(
        &mut self,
        s: &Slot,
        required: bool,
        nullable: bool,
        ty: &Ty,
        at: &str,
    ) -> R<String> {
        let mut c = vec![];
        if required {
            c.push(s.pres.clone());
        }
        if !nullable {
            c.push(imp(&s.pres, &not(&s.null)));
        }
        let ok = and(&[s.pres.clone(), not(&s.null)]);
        let vv = self.valid_v(&s.v, ty, at)?;
        c.push(imp(&ok, &vv));
        Ok(and(&c))
    }

    fn valid_v(&mut self, v: &Sv, ty: &Ty, at: &str) -> R<String> {
        Ok(match (ty, v) {
            (Ty::Bool, Sv::B(_)) => "true".into(),
            (Ty::Int { min, max }, Sv::N { t, scale: 0 }) => in_range(
                t,
                min.map(|x| x as i128).unwrap_or(I64_MIN),
                max.map(|x| x as i128).unwrap_or(I64_MAX),
            ),
            (
                td @ Ty::Decimal {
                    scale,
                    max_fraction_digits,
                    ..
                },
                Sv::N { t, scale: s },
            ) => {
                if s > scale {
                    return unsup(at, "decimal scale exceeds target scale");
                }
                let u = mulc(t, pow10(scale - s).unwrap_or(1));
                let (lo, hi) = td.decimal_unit_bounds().unwrap_or((I64_MIN, I64_MAX));
                let mut c = vec![in_range(&u, lo, hi)];
                if let Some(fd) = max_fraction_digits
                    && fd < scale
                {
                    c.push(format!(
                        "(= (mod {u} {}) 0)",
                        int(pow10(scale - fd).unwrap_or(1))
                    ));
                }
                and(&c)
            }
            (Ty::Enum { values }, Sv::S { id, .. }) => {
                let alts: Vec<String> = values
                    .iter()
                    .filter_map(|x| self.strings.id(x))
                    .map(|i| eq(id, &i.to_string()))
                    .collect();
                or(&alts)
            }
            (
                Ty::String {
                    min_len,
                    max_len,
                    pattern,
                    format,
                    charset,
                },
                Sv::S { len, .. },
            ) => {
                if pattern.is_some() || format.is_some() {
                    return unsup(
                        at,
                        "target string pattern/format is outside the certified fragment",
                    );
                }
                if charset.is_some() {
                    return unsup(
                        at,
                        "target string charset is outside the certified fragment",
                    );
                }
                let mut c = vec![format!("(>= {len} {min_len})")];
                if let Some(m) = max_len {
                    c.push(format!("(<= {len} {m})"));
                }
                and(&c)
            }
            (
                Ty::Identifier {
                    max_len, pattern, ..
                },
                Sv::S { len, .. },
            ) => {
                if pattern.is_some() {
                    return unsup(
                        at,
                        "target identifier pattern is outside the certified fragment",
                    );
                }
                let mut c = vec![format!("(>= {len} 1)")];
                if let Some(m) = max_len {
                    c.push(format!("(<= {len} {m})"));
                }
                and(&c)
            }
            // Values of these static types are only produced from values of the same type; the
            // type checker (and the chain hand-off check) refuses a wider timestamp profile.
            (Ty::Timestamp { .. } | Ty::Date, Sv::S { .. }) => "true".into(),
            // Mirror of `check_value`: the active case must be a case of the closed union and
            // its other properties valid against that case's record.
            (
                Ty::TaggedUnion {
                    discriminator,
                    cases,
                },
                Sv::Union {
                    disc,
                    id,
                    cases: have,
                },
            ) => {
                if disc != discriminator {
                    return unsup(at, "union values with different discriminators");
                }
                let mut c = vec![];
                for p in have {
                    let on = eq(id, &p.tid);
                    match cases.iter().find(|x| x.tag == p.tag) {
                        Some(x) => {
                            let rec = Sv::Rec(p.fields.clone());
                            let vv = self.valid_v(&rec, &x.ty, &format!("{at}<{}>", p.tag))?;
                            c.push(imp(&on, &vv));
                        }
                        None => c.push(not(&on)),
                    }
                }
                and(&c)
            }
            (Ty::Record { fields, closed }, Sv::Rec(m)) => {
                let mut c = vec![];
                if *closed {
                    // Mirror of `check_value`: a closed record rejects every present key it does
                    // not declare (keys that evaluate to Missing are absent at runtime).
                    for (k, s) in m {
                        if !fields.iter().any(|f| &f.name == k) {
                            c.push(not(&s.pres));
                        }
                    }
                }
                for f in fields {
                    let p = format!("{at}.{}", f.name);
                    if let Ty::Opaque { .. } = f.ty {
                        // The runtime guard skips opaque fields (`check_value`); mirror it and
                        // record the gap, so no obligation claims validity over this part.
                        self.unchecked
                            .push(format!("{p}: opaque field is not checked by the runtime"));
                        continue;
                    }
                    match m.get(&f.name) {
                        Some(s) => {
                            let s = s.clone();
                            c.push(self.valid(&s, f.required, f.nullable, &f.ty, &p)?);
                        }
                        None => {
                            if f.required {
                                c.push("false".into());
                            }
                        }
                    }
                }
                and(&c)
            }
            (
                Ty::Vector {
                    item,
                    min_len,
                    max_len,
                    unique,
                },
                Sv::Vec { len, items },
            ) => {
                let mut c = vec![format!("(>= {len} {min_len})")];
                if let Some(m) = max_len {
                    c.push(format!("(<= {len} {m})"));
                }
                let (item, nullable) = item_ty(item);
                for (i, it) in items.iter().enumerate() {
                    let it = it.clone();
                    let vv = self.valid(&it, true, nullable, item, &format!("{at}[{i}]"))?;
                    c.push(imp(&format!("(< {i} {len})"), &vv));
                }
                if *unique {
                    for i in 0..items.len() {
                        for k in i + 1..items.len() {
                            let e = self.eq_slot(&items[i], &items[k]);
                            c.push(imp(&format!("(< {k} {len})"), &not(&e)));
                        }
                    }
                }
                and(&c)
            }
            (Ty::Opaque { .. }, _) => {
                self.unchecked
                    .push(format!("{at}: opaque value is not checked by the runtime"));
                "true".into()
            }
            (t, _) => {
                return unsup(
                    at,
                    format!("value shape does not match type {}", t.kind_name()),
                );
            }
        })
    }

    // ----- expressions -----

    pub fn nav(&mut self, mut s: Slot, path: &[String], at: &str) -> R<Slot> {
        for p in path {
            let c = match &s.v {
                Sv::Rec(m) => m.get(p).cloned().unwrap_or_else(Self::missing),
                // Only the discriminator is readable without `match_tag`.
                Sv::Union { disc, id, .. } if disc == p => Self::present(Sv::S {
                    id: id.clone(),
                    len: format!("(slen {id})"),
                }),
                Sv::Union { .. } => return unsup(at, "path into a tagged union"),
                _ => return unsup(at, "path through non-record"),
            };
            let pres = self.sb(and(&[
                s.pres.clone(),
                or(&[s.null.clone(), c.pres.clone()]),
            ]));
            let null = self.sb(and(&[
                s.pres.clone(),
                or(&[s.null.clone(), and(&[c.pres.clone(), c.null.clone()])]),
            ]));
            s = Slot { pres, null, v: c.v };
        }
        Ok(s)
    }

    fn bad(s: &Res) -> String {
        or(&[s.err.clone(), not(&s.slot.pres), s.slot.null.clone()])
    }

    fn missing() -> Slot {
        Slot {
            pres: "false".into(),
            null: "false".into(),
            v: Sv::B("false".into()),
        }
    }

    fn present(v: Sv) -> Slot {
        Slot {
            pres: "true".into(),
            null: "false".into(),
            v,
        }
    }

    /// Align a numeric payload to `to` scale (used for decimal node conformance).
    fn align(&mut self, v: &Sv, to: u32) -> (Sv, String) {
        match v {
            Sv::N { t, scale } if *scale < to => {
                let r = self.si(mulc(t, pow10(to - scale).unwrap_or(1)));
                let e = out_i64(&r);
                (Sv::N { t: r, scale: to }, e)
            }
            _ => (v.clone(), "false".into()),
        }
    }

    fn merge_v(&mut self, c: &str, a: &Sv, b: &Sv, at: &str) -> R<Sv> {
        Ok(match (a, b) {
            (Sv::B(x), Sv::B(y)) => Sv::B(self.sb(ite(c, x, y))),
            (Sv::N { t: x, scale: sx }, Sv::N { t: y, scale: sy }) => {
                let s = (*sx).max(*sy);
                let x = mulc(x, pow10(s - sx).unwrap_or(1));
                let y = mulc(y, pow10(s - sy).unwrap_or(1));
                Sv::N {
                    t: self.si(ite(c, &x, &y)),
                    scale: s,
                }
            }
            (Sv::S { id: i1, len: l1 }, Sv::S { id: i2, len: l2 }) => Sv::S {
                id: self.si(ite(c, i1, i2)),
                len: self.si(ite(c, l1, l2)),
            },
            (Sv::Rec(x), Sv::Rec(y)) => {
                let mut keys: Vec<String> = x.keys().chain(y.keys()).cloned().collect();
                keys.sort();
                keys.dedup();
                let missing = Slot {
                    pres: "false".into(),
                    null: "false".into(),
                    v: Sv::B("false".into()),
                };
                let mut m = BTreeMap::new();
                for k in keys {
                    let p = x.get(&k).cloned().unwrap_or(missing.clone());
                    let q = y.get(&k).cloned().unwrap_or(missing.clone());
                    let p = if matches!(p.v, Sv::B(ref f) if f == "false") && p.pres == "false" {
                        Slot {
                            v: q.v.clone(),
                            ..p
                        }
                    } else {
                        p
                    };
                    let q = if matches!(q.v, Sv::B(ref f) if f == "false") && q.pres == "false" {
                        Slot {
                            v: p.v.clone(),
                            ..q
                        }
                    } else {
                        q
                    };
                    m.insert(k, self.merge_slot(c, &p, &q, at)?);
                }
                Sv::Rec(m)
            }
            (Sv::Vec { len: l1, items: i1 }, Sv::Vec { len: l2, items: i2 }) => {
                let n = i1.len().max(i2.len());
                let mut items = vec![];
                for i in 0..n {
                    let p = i1.get(i).or(i2.get(i)).cloned().expect("item");
                    let q = i2.get(i).or(i1.get(i)).cloned().expect("item");
                    items.push(self.merge_slot(c, &p, &q, at)?);
                }
                Sv::Vec {
                    len: self.si(ite(c, l1, l2)),
                    items,
                }
            }
            (
                Sv::Union {
                    disc: dx,
                    id: x,
                    cases: cx,
                },
                Sv::Union {
                    disc: dy,
                    id: y,
                    cases: cy,
                },
            ) if dx == dy => {
                // A case only one side has is active only when that side was chosen.
                let mut cases = vec![];
                for p in cx {
                    let fields = match cy.iter().find(|q| q.tag == p.tag) {
                        Some(q) => {
                            let (a, b) = (Sv::Rec(p.fields.clone()), Sv::Rec(q.fields.clone()));
                            match self.merge_v(c, &a, &b, at)? {
                                Sv::Rec(m) => m,
                                _ => return unsup(at, "union case is not a record"),
                            }
                        }
                        None => p.fields.clone(),
                    };
                    cases.push(UnionSv {
                        fields,
                        ..p.clone()
                    });
                }
                cases.extend(
                    cy.iter()
                        .filter(|q| !cx.iter().any(|p| p.tag == q.tag))
                        .cloned(),
                );
                Sv::Union {
                    disc: dx.clone(),
                    id: self.si(ite(c, x, y)),
                    cases,
                }
            }
            // A null literal branch carries no payload: reuse the other side's.
            (x, Sv::B(f)) if f == "false" => x.clone(),
            (Sv::B(f), y) if f == "false" => y.clone(),
            _ => return unsup(at, "branches of incompatible shapes"),
        })
    }

    fn merge_slot(&mut self, c: &str, a: &Slot, b: &Slot, at: &str) -> R<Slot> {
        Ok(Slot {
            pres: self.sb(ite(c, &a.pres, &b.pres)),
            null: self.sb(ite(c, &a.null, &b.null)),
            v: self.merge_v(c, &a.v, &b.v, at)?,
        })
    }

    pub fn encode(&mut self, n: &Node, env: &mut Env) -> R<Res> {
        let mut r = self.encode_raw(n, env)?;
        if let Ty::Decimal { scale, .. } = &n.ty
            && let Sv::N { .. } = r.slot.v
        {
            let (v, mut e) = self.align(&r.slot.v, *scale);
            // `if`, `coalesce` and `match_tag` merge branches of different scales by rescaling the narrower
            // one (`merge_v`); the interpreter rescales the chosen branch in `conform` and
            // raises E_OVERFLOW when it leaves the signed 64-bit range. Every other value is
            // already within that range at its own scale, so the check is exact.
            if matches!(n.op, Op::If | Op::Coalesce { .. } | Op::MatchTag { .. })
                && let Sv::N { t, .. } = &v
            {
                e = or(&[e, out_i64(t)]);
            }
            let ok = and(&[r.slot.pres.clone(), not(&r.slot.null)]);
            r.err = self.sb(or(&[r.err.clone(), and(&[ok, e])]));
            r.slot.v = v;
        } else if matches!(
            n.op,
            Op::If | Op::Coalesce { .. } | Op::MatchTag { .. } | Op::Vector
        ) && has_decimal(&n.ty)
        {
            // Decimals inside a merged record, union or vector are rescaled to the unified type
            // too, with the same overflow check (`conform` recurses in the interpreter).
            let (v, e) = self.conform_v(&r.slot.v, &n.ty);
            let ok = and(&[r.slot.pres.clone(), not(&r.slot.null)]);
            r.err = self.sb(or(&[r.err.clone(), and(&[ok, e])]));
            r.slot.v = v;
        }
        Ok(r)
    }

    /// Mirror of the interpreter's `conform` for composite values: every decimal at the scale
    /// of its static type, and the condition under which rescaling an active part overflows.
    fn conform_v(&mut self, v: &Sv, ty: &Ty) -> (Sv, String) {
        match (ty, v) {
            (Ty::Nullable { of }, _) => self.conform_v(v, of),
            (Ty::Decimal { scale, .. }, Sv::N { .. }) => {
                let (v, e) = self.align(v, *scale);
                let e = match &v {
                    Sv::N { t, .. } => or(&[e, out_i64(t)]),
                    _ => e,
                };
                (v, e)
            }
            (Ty::Record { fields, .. }, Sv::Rec(m)) => {
                let (m, e) = self.conform_fields(m, fields);
                (Sv::Rec(m), e)
            }
            (Ty::Vector { item, .. }, Sv::Vec { len, items }) => {
                let mut errs = vec![];
                let mut out = vec![];
                for (i, it) in items.iter().enumerate() {
                    let (v, e) = self.conform_v(&it.v, item);
                    errs.push(and(&[format!("(< {i} {len})"), not(&it.null), e]));
                    out.push(Slot { v, ..it.clone() });
                }
                let v = Sv::Vec {
                    len: len.clone(),
                    items: out,
                };
                (v, or(&errs))
            }
            (Ty::TaggedUnion { cases: ct, .. }, Sv::Union { disc, id, cases }) => {
                let mut errs = vec![];
                let mut out = vec![];
                for c in cases {
                    let fields = match ct.iter().find(|x| x.tag == c.tag).map(|x| &x.ty) {
                        Some(Ty::Record { fields, .. }) => {
                            let (m, e) = self.conform_fields(&c.fields, fields);
                            errs.push(and(&[eq(id, &c.tid), e]));
                            m
                        }
                        _ => c.fields.clone(),
                    };
                    out.push(UnionSv {
                        fields,
                        ..c.clone()
                    });
                }
                let v = Sv::Union {
                    disc: disc.clone(),
                    id: id.clone(),
                    cases: out,
                };
                (v, or(&errs))
            }
            _ => (v.clone(), "false".into()),
        }
    }

    fn conform_fields(
        &mut self,
        m: &BTreeMap<String, Slot>,
        fields: &[contractlens_core::schema::Field],
    ) -> (BTreeMap<String, Slot>, String) {
        let mut m = m.clone();
        let mut errs = vec![];
        for f in fields {
            if let Some(s) = m.get(&f.name).cloned() {
                let (v, e) = self.conform_v(&s.v, &f.ty);
                errs.push(and(&[s.pres.clone(), not(&s.null), e]));
                m.insert(f.name.clone(), Slot { v, ..s });
            }
        }
        (m, or(&errs))
    }

    fn lifted(&mut self, a: &Res, v: Sv, extra_err: String) -> Res {
        let ok = and(&[a.slot.pres.clone(), not(&a.slot.null)]);
        let err = self.sb(or(&[a.err.clone(), and(&[ok, extra_err])]));
        Res {
            slot: Slot {
                pres: a.slot.pres.clone(),
                null: a.slot.null.clone(),
                v,
            },
            err,
        }
    }

    fn num(v: &Sv, at: &str) -> R<(String, u32)> {
        match v {
            Sv::N { t, scale } => Ok((t.clone(), *scale)),
            _ => unsup(at, "expected a number"),
        }
    }

    fn encode_raw(&mut self, n: &Node, env: &mut Env) -> R<Res> {
        let at = n.at.as_str();
        let f = "false".to_string();
        Ok(match &n.op {
            Op::Field { path } => Res {
                slot: self.nav(env.input.clone(), path, at)?,
                err: f,
            },
            Op::Complement { path } => match env.complement {
                Some(c) => Res {
                    slot: self.nav(c.clone(), path, at)?,
                    err: f,
                },
                None => return unsup(at, "complement not available in this obligation"),
            },
            Op::Item { depth } => Res {
                slot: env.items.get(*depth as usize).cloned().ok_or(Unsupported {
                    at: at.into(),
                    reason: "item scope".into(),
                })?,
                err: f,
            },
            Op::Get { path } => {
                let a = self.encode(&n.args[0], env)?;
                let s = self.nav(a.slot.clone(), path, at)?;
                Res {
                    slot: s,
                    err: a.err,
                }
            }
            Op::Lit { value } => {
                use serde_json::Value as J;
                let slot = match value {
                    J::Null => Slot {
                        pres: "true".into(),
                        null: "true".into(),
                        v: Sv::B("false".into()),
                    },
                    J::Bool(b) => Self::present(Sv::B(b.to_string())),
                    J::Number(_) => match contractlens_core::interp::lit_value(value, &n.ty) {
                        contractlens_core::value::Value::Int(i) => Self::present(Sv::N {
                            t: int(i),
                            scale: 0,
                        }),
                        contractlens_core::value::Value::Dec { units, scale } => {
                            Self::present(Sv::N {
                                t: int(units),
                                scale,
                            })
                        }
                        _ => return unsup(at, "numeric literal"),
                    },
                    J::String(s) => Self::present(self.lit_str(s)),
                    _ => return unsup(at, "composite literal"),
                };
                Res { slot, err: f }
            }
            Op::Record { names } => {
                let mut m = BTreeMap::new();
                let mut errs = vec![];
                for (i, k) in names.iter().enumerate() {
                    let c = self.encode(&n.args[i], env)?;
                    errs.push(c.err.clone());
                    m.insert(k.clone(), c.slot);
                }
                Res {
                    slot: Self::present(Sv::Rec(m)),
                    err: self.sb(or(&errs)),
                }
            }
            Op::Vector => {
                let mut items = vec![];
                let mut errs = vec![];
                for a in &n.args {
                    let c = self.encode(a, env)?;
                    errs.push(Self::bad(&c));
                    items.push(Slot {
                        pres: "true".into(),
                        null: "false".into(),
                        v: c.slot.v,
                    });
                }
                Res {
                    slot: Self::present(Sv::Vec {
                        len: items.len().to_string(),
                        items,
                    }),
                    err: self.sb(or(&errs)),
                }
            }
            Op::MapEnum { cases, default } => {
                let a = self.encode(&n.args[0], env)?;
                let Sv::S { id, .. } = &a.slot.v else {
                    return unsup(at, "map_enum on non-string");
                };
                let id = id.clone();
                let (mut oid, mut olen, mut uncovered) = match default {
                    Some(d) => {
                        let Sv::S { id, len } = self.lit_str(d) else {
                            unreachable!()
                        };
                        (id, len, "false".to_string())
                    }
                    None => ("0".to_string(), "0".to_string(), "true".to_string()),
                };
                for (k, o) in cases.iter().rev() {
                    let kid = self.strings.id(k).expect("case").to_string();
                    let Sv::S { id: vid, len: vlen } = self.lit_str(o) else {
                        unreachable!()
                    };
                    let c = eq(&id, &kid);
                    oid = ite(&c, &vid, &oid);
                    olen = ite(&c, &vlen, &olen);
                    uncovered = ite(&c, "false", &uncovered);
                }
                let v = Sv::S {
                    id: self.si(oid),
                    len: self.si(olen),
                };
                let unc = self.sb(uncovered);
                self.lifted(&a, v, unc)
            }
            Op::If => {
                let c = self.encode(&n.args[0], env)?;
                let Sv::B(cv) = &c.slot.v else {
                    return unsup(at, "non-boolean condition");
                };
                let cv = cv.clone();
                let t = self.encode(&n.args[1], env)?;
                let o = self.encode(&n.args[2], env)?;
                let cbad = Self::bad(&c);
                let err = self.sb(or(&[
                    cbad.clone(),
                    and(&[not(&cbad), ite(&cv, &t.err, &o.err)]),
                ]));
                let slot = self.merge_slot(&cv, &t.slot, &o.slot, at)?;
                Res { slot, err }
            }
            Op::Eq | Op::Ne => {
                let a = self.encode(&n.args[0], env)?;
                let b = self.encode(&n.args[1], env)?;
                let e = self.eq_slot(&a.slot, &b.slot);
                let v = if matches!(n.op, Op::Eq) { e } else { not(&e) };
                Res {
                    slot: Self::present(Sv::B(v)),
                    err: self.sb(or(&[a.err, b.err])),
                }
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let a = self.encode(&n.args[0], env)?;
                let b = self.encode(&n.args[1], env)?;
                let (x, sx) = Self::num(&a.slot.v, at)?;
                let (y, sy) = Self::num(&b.slot.v, at)?;
                let s = sx.max(sy);
                let x = mulc(&x, pow10(s - sx).unwrap_or(1));
                let y = mulc(&y, pow10(s - sy).unwrap_or(1));
                let op = match n.op {
                    Op::Lt => "<",
                    Op::Le => "<=",
                    Op::Gt => ">",
                    _ => ">=",
                };
                let err = self.sb(or(&[Self::bad(&a), Self::bad(&b)]));
                Res {
                    slot: Self::present(Sv::B(self.sb(format!("({op} {x} {y})")))),
                    err,
                }
            }
            Op::And | Op::Or => {
                let is_and = matches!(n.op, Op::And);
                let mut parts = vec![];
                for a in &n.args {
                    let r = self.encode(a, env)?;
                    let Sv::B(v) = &r.slot.v else {
                        return unsup(at, "non-boolean operand");
                    };
                    parts.push((Self::bad(&r), v.clone()));
                }
                // err = bad1 ∨ (cont1 ∧ (bad2 ∨ (cont2 ∧ ...)))
                let mut err = "false".to_string();
                for (bad, v) in parts.iter().rev() {
                    let cont = if is_and { v.clone() } else { not(v) };
                    err = or(&[bad.clone(), and(&[cont, err])]);
                }
                let vals: Vec<String> = parts.iter().map(|p| p.1.clone()).collect();
                let v = if is_and { and(&vals) } else { or(&vals) };
                Res {
                    slot: Self::present(Sv::B(self.sb(v))),
                    err: self.sb(err),
                }
            }
            Op::Not => {
                let a = self.encode(&n.args[0], env)?;
                let Sv::B(v) = &a.slot.v else {
                    return unsup(at, "non-boolean operand");
                };
                Res {
                    slot: Self::present(Sv::B(not(v))),
                    err: Self::bad(&a),
                }
            }
            Op::IsMissing | Op::IsNull | Op::IsPresent => {
                let a = self.encode(&n.args[0], env)?;
                let v = match n.op {
                    Op::IsMissing => not(&a.slot.pres),
                    Op::IsNull => and(&[a.slot.pres.clone(), a.slot.null.clone()]),
                    _ => and(&[a.slot.pres.clone(), not(&a.slot.null)]),
                };
                Res {
                    slot: Self::present(Sv::B(self.sb(v))),
                    err: a.err,
                }
            }
            Op::Coalesce {
                has_missing,
                has_null,
            } => {
                let v = self.encode(&n.args[0], env)?;
                let mut slot = v.slot.clone();
                let mut errs = vec![v.err.clone()];
                let mut idx = 1;
                let is_missing = not(&v.slot.pres);
                let is_null = and(&[v.slot.pres.clone(), v.slot.null.clone()]);
                let mut m_alt = None;
                if *has_missing {
                    let m = self.encode(&n.args[idx], env)?;
                    idx += 1;
                    errs.push(and(&[is_missing.clone(), m.err.clone()]));
                    m_alt = Some(m.slot);
                }
                if *has_null {
                    let nn = self.encode(&n.args[idx], env)?;
                    errs.push(and(&[is_null.clone(), nn.err.clone()]));
                    slot = self.merge_slot(&is_null, &nn.slot, &slot, at)?;
                }
                if let Some(m) = m_alt {
                    slot = self.merge_slot(&is_missing, &m, &slot, at)?;
                }
                Res {
                    slot,
                    err: self.sb(or(&errs)),
                }
            }
            Op::Add | Op::Sub | Op::Mul => {
                let a = self.encode(&n.args[0], env)?;
                let b = self.encode(&n.args[1], env)?;
                let (x, sx) = Self::num(&a.slot.v, at)?;
                let (y, sy) = Self::num(&b.slot.v, at)?;
                let pre = or(&[Self::bad(&a), Self::bad(&b)]);
                let (r, s, mut e) = match n.op {
                    Op::Mul => {
                        let lit = |nd: &Node| matches!(nd.op, Op::Lit { .. });
                        if !lit(&n.args[0]) && !lit(&n.args[1]) {
                            return unsup(at, "non-linear multiplication of two variables");
                        }
                        (self.si(format!("(* {x} {y})")), sx + sy, vec![])
                    }
                    _ => {
                        let s = sx.max(sy);
                        let xa = self.si(mulc(&x, pow10(s - sx).unwrap_or(1)));
                        let ya = self.si(mulc(&y, pow10(s - sy).unwrap_or(1)));
                        let op = if matches!(n.op, Op::Add) { "+" } else { "-" };
                        let r = self.si(format!("({op} {xa} {ya})"));
                        (r, s, vec![out_i64(&xa), out_i64(&ya)])
                    }
                };
                e.push(out_i64(&r));
                let err = self.sb(or(&[pre.clone(), and(&[not(&pre), or(&e)])]));
                Res {
                    slot: Self::present(Sv::N { t: r, scale: s }),
                    err,
                }
            }
            Op::Neg => {
                let a = self.encode(&n.args[0], env)?;
                let (x, s) = Self::num(&a.slot.v, at)?;
                let r = self.si(format!("(- {x})"));
                let e = out_i64(&r);
                self.lifted(&a, Sv::N { t: r, scale: s }, e)
            }
            Op::ExactMinorUnits { scale: t } => {
                let a = self.encode(&n.args[0], env)?;
                let (x, s) = Self::num(&a.slot.v, at)?;
                let (r, e) = if *t >= s {
                    let r = self.si(mulc(&x, pow10(t - s).unwrap_or(1)));
                    let e = out_i64(&r);
                    (r, e)
                } else {
                    let d = pow10(s - t).unwrap_or(1);
                    (
                        self.si(format!("(div {x} {})", int(d))),
                        format!("(not (= (mod {x} {}) 0))", int(d)),
                    )
                };
                self.lifted(&a, Sv::N { t: r, scale: 0 }, e)
            }
            Op::FromMinorUnits { scale } => {
                let a = self.encode(&n.args[0], env)?;
                let (x, _) = Self::num(&a.slot.v, at)?;
                self.lifted(
                    &a,
                    Sv::N {
                        t: x,
                        scale: *scale,
                    },
                    "false".into(),
                )
            }
            Op::Rescale { scale: t, rounding } => {
                let a = self.encode(&n.args[0], env)?;
                let (x, s) = Self::num(&a.slot.v, at)?;
                let (r, e) = if *t >= s {
                    let r = self.si(mulc(&x, pow10(t - s).unwrap_or(1)));
                    let e = out_i64(&r);
                    (r, e)
                } else {
                    let (v, e) = div_round(&x, pow10(s - t).unwrap_or(1), *rounding);
                    let r = self.si(v);
                    (r.clone(), or(&[e, out_i64(&r)]))
                };
                self.lifted(&a, Sv::N { t: r, scale: *t }, e)
            }
            Op::ScaleRatio {
                numer,
                denom,
                scale: t,
                rounding,
            } => {
                let a = self.encode(&n.args[0], env)?;
                let (x, s) = Self::num(&a.slot.v, at)?;
                let k = (*numer as i128).checked_mul(pow10(*t).unwrap_or(1));
                let d = (*denom as i128).checked_mul(pow10(s).unwrap_or(1));
                let (Some(k), Some(d)) = (k, d) else {
                    return unsup(at, "ratio constants overflow i128");
                };
                if d <= 0 {
                    return unsup(at, "non-positive ratio denominator");
                }
                let nn = self.si(mulc(&x, k));
                let ovf128 = not(&in_range(&nn, i128::MIN, i128::MAX));
                let (v, e) = div_round(&nn, d, *rounding);
                let r = self.si(v);
                let err = or(&[ovf128.clone(), and(&[not(&ovf128), or(&[e, out_i64(&r)])])]);
                self.lifted(&a, Sv::N { t: r, scale: *t }, err)
            }
            Op::CastExact { to } => {
                let a = self.encode(&n.args[0], env)?;
                let (v, e) = match (to, &a.slot.v) {
                    (Ty::Int { min, max }, Sv::N { t, scale }) => {
                        let d = pow10(*scale).unwrap_or(1);
                        let r = self.si(format!("(div {t} {})", int(d)));
                        let lo = min.map(|x| x as i128).unwrap_or(I64_MIN);
                        let hi = max.map(|x| x as i128).unwrap_or(I64_MAX);
                        (
                            Sv::N {
                                t: r.clone(),
                                scale: 0,
                            },
                            or(&[
                                format!("(not (= (mod {t} {}) 0))", int(d)),
                                not(&in_range(&r, lo, hi)),
                            ]),
                        )
                    }
                    (td @ Ty::Decimal { scale: ts, .. }, Sv::N { t, scale }) => {
                        let (r, e0) = if ts >= scale {
                            (
                                self.si(mulc(t, pow10(ts - scale).unwrap_or(1))),
                                "false".to_string(),
                            )
                        } else {
                            let d = pow10(scale - ts).unwrap_or(1);
                            (
                                self.si(format!("(div {t} {})", int(d))),
                                format!("(not (= (mod {t} {}) 0))", int(d)),
                            )
                        };
                        let nv = Sv::N { t: r, scale: *ts };
                        let ok = self.valid_v(&nv, td, at)?;
                        (nv, or(&[e0, not(&ok)]))
                    }
                    (Ty::Bool, Sv::B(_)) => (a.slot.v.clone(), "false".into()),
                    (
                        ty @ (Ty::Enum { .. } | Ty::String { .. } | Ty::Identifier { .. }),
                        Sv::S { .. },
                    ) => {
                        let ok = self.valid_v(&a.slot.v, ty, at)?;
                        (a.slot.v.clone(), not(&ok))
                    }
                    _ => return unsup(at, "cast outside the certified fragment"),
                };
                self.lifted(&a, v, e)
            }
            Op::Len => {
                let a = self.encode(&n.args[0], env)?;
                let Sv::Vec { len, .. } = &a.slot.v else {
                    return unsup(at, "len on non-vector");
                };
                let v = Sv::N {
                    t: len.clone(),
                    scale: 0,
                };
                self.lifted(&a, v, "false".into())
            }
            Op::Index { index } => {
                let a = self.encode(&n.args[0], env)?;
                let Sv::Vec { len, items } = &a.slot.v else {
                    return unsup(at, "index on non-vector");
                };
                let oob = format!("(<= {len} {index})");
                let (v, item_null) = match items.get(*index as usize) {
                    Some(it) => (it.v.clone(), it.null.clone()),
                    None => {
                        // Index beyond the profile bound: always out of range within the profile.
                        let e = "true".to_string();
                        let r = self.lifted(&a, Sv::B("false".into()), e);
                        return Ok(r);
                    }
                };
                let mut r = self.lifted(&a, v, oob);
                if item_null != "false" {
                    let null = or(&[a.slot.null.clone(), item_null]);
                    r.slot.null = self.sb(and(&[a.slot.pres.clone(), null]));
                }
                r
            }
            Op::Lookup { key } => {
                let a = self.encode(&n.args[0], env)?;
                let f = self.encode(&n.args[1], env)?;
                let Sv::Vec { len, items } = a.slot.v.clone() else {
                    return unsup(at, "lookup on non-vector");
                };
                let mut errs = vec![Self::bad(&f)];
                let mut hits: Vec<String> = vec![];
                let mut out = Self::missing();
                for (i, it) in items.iter().enumerate() {
                    let live = format!("(< {i} {len})");
                    let k = self.nav(it.clone(), key, at)?;
                    errs.push(and(&[live.clone(), or(&[not(&k.pres), k.null.clone()])]));
                    let same = self.eq_v(&k.v, &f.slot.v);
                    let hit = self.sb(and(&[live, same]));
                    // Two matching items exceed the declared bound of one.
                    errs.extend(hits.iter().map(|h| and(&[h.clone(), hit.clone()])));
                    out = match &out.v {
                        Sv::B(x) if x == "false" && out.pres == "false" => Slot {
                            pres: hit.clone(),
                            ..it.clone()
                        },
                        _ => {
                            let found = Self::present(it.v.clone());
                            self.merge_slot(&hit, &found, &out, at)?
                        }
                    };
                    hits.push(hit);
                }
                let e = or(&errs);
                let r = self.lifted(&a, out.v.clone(), e);
                Res {
                    slot: Slot {
                        pres: self.sb(and(&[
                            a.slot.pres.clone(),
                            or(&[a.slot.null.clone(), out.pres]),
                        ])),
                        ..r.slot
                    },
                    err: r.err,
                }
            }
            Op::MatchTag {
                tags, has_default, ..
            } => {
                let a = self.encode(&n.args[0], env)?;
                let Sv::Union { disc, id, cases } = a.slot.v.clone() else {
                    return unsup(at, "match_tag on a value that is not a tagged union");
                };
                // (condition, body result); the tag is always one of `cases`.
                let mut branches: Vec<(String, Res)> = vec![];
                let mut default: Option<(Vec<String>, Res)> = None;
                let mut uncovered = vec![];
                for c in &cases {
                    let on = eq(&id, &c.tid);
                    let (item, idx) = match tags.iter().position(|t| *t == c.tag) {
                        Some(i) => (Self::case_rec(&disc, c), 1 + i),
                        None if *has_default => {
                            if let Some((conds, _)) = &mut default {
                                conds.push(on);
                                continue;
                            }
                            (a.slot.v.clone(), 1 + tags.len())
                        }
                        None => {
                            uncovered.push(on);
                            continue;
                        }
                    };
                    let Some(body) = n.args.get(idx) else {
                        return unsup(at, "match_tag without a body for a tag");
                    };
                    env.items.push(Self::present(item));
                    let b = self.encode(body, env);
                    env.items.pop();
                    if idx == 1 + tags.len() {
                        default = Some((vec![on], b?));
                    } else {
                        branches.push((on, b?));
                    }
                }
                branches.extend(default.map(|(c, r)| (or(&c), r)));
                let mut errs = uncovered;
                errs.extend(
                    branches
                        .iter()
                        .map(|(on, b)| and(&[on.clone(), b.err.clone()])),
                );
                let mut it = branches.into_iter().rev();
                let Some((_, last)) = it.next() else {
                    return unsup(at, "match_tag covers no tag of the value");
                };
                let mut out = last.slot;
                for (on, b) in it {
                    out = self.merge_slot(&on, &b.slot, &out, at)?;
                }
                let ok = and(&[a.slot.pres.clone(), not(&a.slot.null)]);
                let null = or(&[a.slot.null.clone(), and(&[out.pres.clone(), out.null])]);
                Res {
                    slot: Slot {
                        pres: self.sb(and(&[
                            a.slot.pres.clone(),
                            or(&[a.slot.null.clone(), out.pres]),
                        ])),
                        null: self.sb(and(&[a.slot.pres.clone(), null])),
                        v: out.v,
                    },
                    err: self.sb(or(&[a.err.clone(), and(&[ok, or(&errs)])])),
                }
            }
            Op::Tagged {
                discriminator,
                tag,
                names,
            } => {
                let mut fields = BTreeMap::new();
                let mut errs = vec![];
                for (i, k) in names.iter().enumerate() {
                    let c = self.encode(&n.args[i], env)?;
                    errs.push(c.err.clone());
                    fields.insert(k.clone(), c.slot);
                }
                let tid = self.strings.id(tag).expect("tag collected").to_string();
                let v = Sv::Union {
                    disc: discriminator.clone(),
                    id: tid.clone(),
                    cases: vec![UnionSv {
                        tag: tag.clone(),
                        tid,
                        fields,
                    }],
                };
                Res {
                    slot: Self::present(v),
                    err: self.sb(or(&errs)),
                }
            }
            Op::Vmap => {
                let a = self.encode(&n.args[0], env)?;
                let Sv::Vec { len, items } = a.slot.v.clone() else {
                    return unsup(at, "vmap on non-vector");
                };
                let mut out = vec![];
                let mut errs = vec![];
                for (i, it) in items.iter().enumerate() {
                    env.items.push(it.clone());
                    let r = self.encode(&n.args[1], env);
                    env.items.pop();
                    let r = r?;
                    errs.push(and(&[format!("(< {i} {len})"), Self::bad(&r)]));
                    out.push(Slot {
                        pres: "true".into(),
                        null: "false".into(),
                        v: r.slot.v,
                    });
                }
                let e = or(&errs);
                self.lifted(&a, Sv::Vec { len, items: out }, e)
            }
            // Every other operation (RUNTIME_ONLY_OPS, and any operation this encoder does not
            // know) is outside the certified fragment: never treated as supported.
            other => {
                return unsup(
                    at,
                    format!(
                        "operation '{}' is runtime-only (outside the proof fragment)",
                        op_name(other)
                    ),
                );
            }
        })
    }

    /// Evaluate a list of outputs into a record slot (fields that evaluate to Missing are absent).
    pub fn outputs(&mut self, outs: &[contractlens_core::ir::Output], env: &mut Env) -> R<Res> {
        let mut m = BTreeMap::new();
        let mut errs = vec![];
        for o in outs {
            let r = self.encode(&o.node, env)?;
            errs.push(r.err);
            m.insert(o.name.clone(), r.slot);
        }
        Ok(Res {
            slot: Self::present(Sv::Rec(m)),
            err: self.sb(or(&errs)),
        })
    }
}

fn op_name(o: &Op) -> String {
    serde_json::to_value(o)
        .ok()
        .and_then(|v| v.get("op").and_then(|x| x.as_str().map(String::from)))
        .unwrap_or_default()
}
