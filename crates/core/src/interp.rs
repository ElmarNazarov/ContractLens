//! Reference interpreter (CL-FR-13). Deterministic, pure, effect-free. Every failure is a
//! typed error with a stable code and the DSL location (`at`) that produced it.
//!
//! Semantics summary (normative, mirrored by the SMT encoder):
//! * Unary value ops (`map_enum`, unit conversions, casts, `len`, `index`, `vmap`, `get`,
//!   `neg`, `parse_int`, `to_string`, `ts_date`, `split`, `filter`, `fold`, `lookup`,
//!   `match_tag`, `plugin`) are *lifted* in their (first) operand: Missing -> Missing, Null -> Null.
//!   `join` is lifted in both vectors (left first).
//! * `join`/`lookup` keys are compared with `eq`; an absent key (or `find`) fails with
//!   `E_MISSING` / `E_NULL`; more matches than the declared bound is `E_JOIN_BOUND`.
//! * `filter`/`fold` evaluate their predicate/body once per item in list order; an absent
//!   predicate result, fold init or fold body result fails with `E_MISSING` / `E_NULL`.
//!   `split` fails with `E_SPLIT` when there are more than `max_parts` parts.
//! * Binary arithmetic, ordering comparisons, boolean connectives, `if` conditions and `concat`
//!   fail with `E_MISSING` / `E_NULL` on absent operands.
//! * `eq`/`ne` are structural and total (Missing == Missing, Null == Null, numbers by value).
//! * `and`/`or`/`if`/`coalesce` evaluate lazily left to right.
//! * All integers and decimal units must stay within the signed 64-bit range (`E_OVERFLOW`).
use crate::decimal::{
    div_round, fmt_decimal, in_i64, parse_decimal, pow10, rescale_exact, rescale_round,
};
use crate::dsl::Mode;
use crate::ir::{Node, Op, Output, TransformIr};
use crate::schema::Ty;
use crate::value::{Value, check_value, from_json_typed, to_json_typed};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtError {
    pub code: String,
    pub at: String,
    pub message: String,
}

impl RtError {
    pub fn new(code: &str, at: &str, msg: impl Into<String>) -> Self {
        RtError {
            code: code.into(),
            at: at.into(),
            message: msg.into(),
        }
    }
}

impl std::fmt::Display for RtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at {}: {}", self.code, self.at, self.message)
    }
}
impl std::error::Error for RtError {}

pub struct Env<'a> {
    pub input: &'a Value,
    pub complement: Option<&'a Value>,
    pub items: Vec<Value>,
}

fn absent(v: &Value, at: &str, what: &str) -> RtError {
    match v {
        Value::Missing => RtError::new("E_MISSING", at, format!("{what}: operand is missing")),
        _ => RtError::new("E_NULL", at, format!("{what}: operand is null")),
    }
}

fn ovf(at: &str) -> RtError {
    RtError::new("E_OVERFLOW", at, "value outside the signed 64-bit range")
}

fn chk(v: i128, at: &str) -> Result<i128, RtError> {
    if in_i64(v) { Ok(v) } else { Err(ovf(at)) }
}

/// `(floor(u / 10^k), u is a multiple of 10^k)` for any `k`, without overflow.
fn floor_div_pow10(mut u: i128, mut k: u32) -> (i128, bool) {
    let mut exact = true;
    while k > 0 {
        let step = k.min(36);
        let d = pow10(step).expect("10^36 fits i128");
        exact &= u.rem_euclid(d) == 0;
        u = u.div_euclid(d);
        k -= step;
    }
    (u, exact)
}

/// Exact numeric ordering of `a.0 * 10^-a.1` and `b.0 * 10^-b.1`. Total: never rescales
/// into a common scale (which can overflow i128 for mixed scales).
pub fn num_cmp(a: (i128, u32), b: (i128, u32)) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if a.1 > b.1 {
        return num_cmp(b, a).reverse();
    }
    // a.1 <= b.1: compare a.0 * 10^d with b.0, i.e. a.0 with b.0 / 10^d.
    let (q, exact) = floor_div_pow10(b.0, b.1 - a.1);
    match a.0.cmp(&q) {
        Ordering::Equal if exact => Ordering::Equal,
        Ordering::Equal => Ordering::Less,
        o => o,
    }
}

/// Structural equality used by `eq`, collision checks and round-trip comparison.
pub fn val_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Missing, Value::Missing) | (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| val_eq(p, q))
        }
        (Value::Rec(x), Value::Rec(y)) => {
            let kx: Vec<&String> = x
                .iter()
                .filter(|(_, v)| **v != Value::Missing)
                .map(|(k, _)| k)
                .collect();
            let ky: Vec<&String> = y
                .iter()
                .filter(|(_, v)| **v != Value::Missing)
                .map(|(k, _)| k)
                .collect();
            kx == ky && kx.iter().all(|k| val_eq(&x[*k], &y[*k]))
        }
        _ => match (a.num(), b.num()) {
            (Some(p), Some(q)) => num_cmp(p, q) == std::cmp::Ordering::Equal,
            _ => false,
        },
    }
}

/// Bring a computed value to the representation of its static type (decimal scale),
/// recursively through vector items and record fields: a vector built from items of different
/// scales (`[1.5, 1.50]`) is brought to the unified item type, so equality-based checks
/// (uniqueness) and canonical output see one representation.
fn conform(v: Value, ty: &Ty, at: &str) -> Result<Value, RtError> {
    match (ty, v) {
        (Ty::Vector { item, .. }, Value::List(xs)) if has_decimal(item) => Ok(Value::List(
            xs.into_iter()
                .map(|x| conform(x, item, at))
                .collect::<Result<_, _>>()?,
        )),
        (Ty::Record { fields, .. }, Value::Rec(mut m)) if has_decimal(ty) => {
            for f in fields {
                if let Some(x) = m.remove(&f.name) {
                    m.insert(f.name.clone(), conform(x, &f.ty, at)?);
                }
            }
            Ok(Value::Rec(m))
        }
        (Ty::Nullable { .. }, Value::Null) => Ok(Value::Null),
        (Ty::Nullable { of }, v) => conform(v, of, at),
        (
            Ty::TaggedUnion {
                discriminator,
                cases,
            },
            Value::Rec(m),
        ) if has_decimal(ty) => {
            let case = match m.get(discriminator) {
                Some(Value::Str(t)) => cases.iter().find(|c| &c.tag == t),
                _ => None,
            };
            match case {
                Some(c) => conform(Value::Rec(m), &c.ty, at),
                None => Ok(Value::Rec(m)),
            }
        }
        (ty, v) => conform_scalar(v, ty, at),
    }
}

pub fn has_decimal(t: &Ty) -> bool {
    match t {
        Ty::Decimal { .. } => true,
        Ty::Vector { item, .. } => has_decimal(item),
        Ty::Record { fields, .. } => fields.iter().any(|f| has_decimal(&f.ty)),
        Ty::Nullable { of } => has_decimal(of),
        Ty::TaggedUnion { cases, .. } => cases.iter().any(|c| has_decimal(&c.ty)),
        _ => false,
    }
}

fn conform_scalar(v: Value, ty: &Ty, at: &str) -> Result<Value, RtError> {
    match (ty, &v) {
        (Ty::Decimal { scale, .. }, Value::Int(x)) => Ok(Value::Dec {
            units: chk(rescale_exact(*x, 0, *scale).ok_or_else(|| ovf(at))?, at)?,
            scale: *scale,
        }),
        (Ty::Decimal { scale, .. }, Value::Dec { units, scale: s }) if s != scale => {
            if s > scale {
                return Err(RtError::new(
                    "E_INTERNAL",
                    at,
                    "decimal scale larger than its static type",
                ));
            }
            Ok(Value::Dec {
                units: chk(
                    rescale_exact(*units, *s, *scale).ok_or_else(|| ovf(at))?,
                    at,
                )?,
                scale: *scale,
            })
        }
        _ => Ok(v),
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// UTC calendar date of an RFC 3339 timestamp.
pub fn ts_to_utc_date(s: &str) -> Option<String> {
    ts_to_date(s, 0)
}

/// Calendar date of an RFC 3339 timestamp at a fixed offset of `tz_offset` seconds east of UTC
/// (the instant is converted, never the wall-clock text).
pub fn ts_to_date(s: &str, tz_offset: i64) -> Option<String> {
    let ((y, m, d), secs, off) = crate::schema::parse_timestamp(s)?;
    let total = days_from_civil(y, m, d) * 86400 + secs - off + tz_offset;
    let (yy, mm, dd) = civil_from_days(total.div_euclid(86400));
    if !(0..=9999).contains(&yy) {
        return None;
    }
    Some(format!("{yy:04}-{mm:02}-{dd:02}"))
}

/// Seconds east of UTC of a fixed offset written `+hh:mm` or `-hh:mm` (hh <= 23, mm <= 59).
/// Named zones are not accepted: there is no pinned time zone database.
pub fn parse_fixed_offset(z: &str) -> Option<i64> {
    let b = z.as_bytes();
    if b.len() != 6 || b[3] != b':' {
        return None;
    }
    let sign = match b[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let num = |x: &[u8]| -> Option<i64> {
        if x.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(x).ok()?.parse().ok()
        } else {
            None
        }
    };
    let (h, m) = (num(&b[1..3])?, num(&b[4..6])?);
    if h > 23 || m > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60))
}

/// Value of a literal node. A literal that does not denote a value of its type exactly (a
/// malformed number, `1.234` at scale 2) yields [`Value::Missing`], never an approximation;
/// the interpreter itself uses [`lit_value_checked`], which reports `E_INTERNAL`.
pub fn lit_value(v: &serde_json::Value, ty: &Ty) -> Value {
    lit_value_checked(v, ty, "").unwrap_or(Value::Missing)
}

/// Value of a literal node, or `E_INTERNAL` when the literal does not denote a value of its
/// type exactly (only an IR that did not come from the type checker can contain one).
pub fn lit_value_checked(v: &serde_json::Value, ty: &Ty, at: &str) -> Result<Value, RtError> {
    use serde_json::Value as J;
    let bad = |m: &str| RtError::new("E_INTERNAL", at, format!("literal {v}: {m}"));
    Ok(match v {
        J::Null => Value::Null,
        J::Bool(b) => Value::Bool(*b),
        J::Number(n) => {
            let (u, s) = parse_decimal(&n.to_string()).map_err(|_| bad("not a decimal"))?;
            match ty {
                Ty::Decimal { scale, .. } => Value::Dec {
                    units: rescale_exact(u, s, *scale)
                        .ok_or_else(|| bad("not representable at its scale"))?,
                    scale: *scale,
                },
                Ty::Int { .. } => {
                    Value::Int(rescale_exact(u, s, 0).ok_or_else(|| bad("not an integer"))?)
                }
                _ => return Err(bad("numeric literal of a non-numeric type")),
            }
        }
        J::String(s) => Value::Str(s.clone()),
        _ => return Err(bad("composite literal")),
    })
}

pub fn eval(n: &Node, env: &mut Env) -> Result<Value, RtError> {
    let v = eval_raw(n, env)?;
    conform(v, &n.ty, &n.at)
}

fn eval_raw(n: &Node, env: &mut Env) -> Result<Value, RtError> {
    let at = n.at.as_str();
    // Operands are looked up, never indexed: an IR with the wrong arity (not produced by the
    // type checker) is an internal error, not a panic.
    macro_rules! arg {
        ($i:expr) => {
            eval(
                n.args.get($i).ok_or_else(|| {
                    RtError::new("E_INTERNAL", at, format!("operand {} missing", $i))
                })?,
                env,
            )?
        };
    }
    let body = |i: usize| {
        n.args
            .get(i)
            .ok_or_else(|| RtError::new("E_INTERNAL", at, format!("operand {i} missing")))
    };
    macro_rules! lifted {
        ($v:expr) => {{
            let v = $v;
            if v.is_absent() {
                return Ok(v);
            }
            v
        }};
    }
    Ok(match &n.op {
        Op::Field { path } => env.input.at_path(path),
        Op::Complement { path } => match env.complement {
            Some(c) => c.at_path(path),
            None => {
                return Err(RtError::new(
                    "E_COMPLEMENT_MISSING",
                    at,
                    "no complement supplied",
                ));
            }
        },
        Op::Item { depth } => env
            .items
            .get(*depth as usize)
            .cloned()
            .ok_or_else(|| RtError::new("E_INTERNAL", at, "item out of scope"))?,
        Op::Get { path } => {
            let v = lifted!(arg!(0));
            match v {
                Value::Rec(_) => v.at_path(path),
                _ => return Err(RtError::new("E_TYPE", at, "get on non-record")),
            }
        }
        Op::Lit { value } => lit_value_checked(value, &n.ty, at)?,
        Op::Record { names } => {
            let mut m = BTreeMap::new();
            for (i, k) in names.iter().enumerate() {
                let v = arg!(i);
                if v != Value::Missing {
                    m.insert(k.clone(), v);
                }
            }
            Value::Rec(m)
        }
        Op::Vector => {
            let mut out = vec![];
            for i in 0..n.args.len() {
                let v = arg!(i);
                if v.is_absent() {
                    return Err(absent(&v, at, "vector item"));
                }
                out.push(v);
            }
            Value::List(out)
        }
        Op::MapEnum { cases, default } => {
            let v = lifted!(arg!(0));
            let Value::Str(s) = &v else {
                return Err(RtError::new("E_TYPE", at, "map_enum on non-string"));
            };
            match cases.iter().find(|(k, _)| k == s) {
                Some((_, o)) => Value::Str(o.clone()),
                None => match default {
                    Some(d) => Value::Str(d.clone()),
                    None => {
                        return Err(RtError::new(
                            "E_ENUM_UNCOVERED",
                            at,
                            format!("value '{s}' is not covered"),
                        ));
                    }
                },
            }
        }
        Op::If => {
            let c = arg!(0);
            match c {
                Value::Bool(true) => arg!(1),
                Value::Bool(false) => arg!(2),
                other => return Err(absent(&other, at, "if condition")),
            }
        }
        Op::Eq => Value::Bool(val_eq(&arg!(0), &arg!(1))),
        Op::Ne => Value::Bool(!val_eq(&arg!(0), &arg!(1))),
        Op::Lt | Op::Le | Op::Gt | Op::Ge => {
            let a = arg!(0);
            if a.is_absent() {
                return Err(absent(&a, at, "comparison"));
            }
            let b = arg!(1);
            if b.is_absent() {
                return Err(absent(&b, at, "comparison"));
            }
            let (Some(x), Some(y)) = (a.num(), b.num()) else {
                return Err(RtError::new("E_TYPE", at, "comparison of non-numbers"));
            };
            let o = num_cmp(x, y);
            use std::cmp::Ordering::*;
            Value::Bool(match n.op {
                Op::Lt => o == Less,
                Op::Le => o != Greater,
                Op::Gt => o == Greater,
                _ => o != Less,
            })
        }
        Op::And | Op::Or => {
            let is_and = matches!(n.op, Op::And);
            for i in 0..n.args.len() {
                match arg!(i) {
                    Value::Bool(b) => {
                        if is_and && !b {
                            return Ok(Value::Bool(false));
                        }
                        if !is_and && b {
                            return Ok(Value::Bool(true));
                        }
                    }
                    other => return Err(absent(&other, at, "boolean operand")),
                }
            }
            Value::Bool(is_and)
        }
        Op::Not => match arg!(0) {
            Value::Bool(b) => Value::Bool(!b),
            other => return Err(absent(&other, at, "not")),
        },
        Op::IsMissing => Value::Bool(arg!(0) == Value::Missing),
        Op::IsNull => Value::Bool(arg!(0) == Value::Null),
        Op::IsPresent => Value::Bool(!arg!(0).is_absent()),
        Op::Coalesce {
            has_missing,
            has_null,
        } => {
            let v = arg!(0);
            let null_idx = if *has_missing { 2 } else { 1 };
            match v {
                Value::Missing if *has_missing => arg!(1),
                Value::Null if *has_null => arg!(null_idx),
                other => other,
            }
        }
        Op::Add | Op::Sub | Op::Mul => {
            let a = arg!(0);
            if a.is_absent() {
                return Err(absent(&a, at, "arithmetic"));
            }
            let b = arg!(1);
            if b.is_absent() {
                return Err(absent(&b, at, "arithmetic"));
            }
            let (Some((x, sx)), Some((y, sy))) = (a.num(), b.num()) else {
                return Err(RtError::new("E_TYPE", at, "arithmetic on non-numbers"));
            };
            let (r, s) = match n.op {
                Op::Mul => (x.checked_mul(y).ok_or_else(|| ovf(at))?, sx + sy),
                _ => {
                    let s = sx.max(sy);
                    let xa = chk(rescale_exact(x, sx, s).ok_or_else(|| ovf(at))?, at)?;
                    let ya = chk(rescale_exact(y, sy, s).ok_or_else(|| ovf(at))?, at)?;
                    (
                        if matches!(n.op, Op::Add) {
                            xa + ya
                        } else {
                            xa - ya
                        },
                        s,
                    )
                }
            };
            let r = chk(r, at)?;
            if matches!(n.ty, Ty::Int { .. }) {
                Value::Int(r)
            } else {
                Value::Dec { units: r, scale: s }
            }
        }
        Op::Neg => {
            let v = lifted!(arg!(0));
            match v {
                Value::Int(x) => Value::Int(chk(-x, at)?),
                Value::Dec { units, scale } => Value::Dec {
                    units: chk(-units, at)?,
                    scale,
                },
                _ => return Err(RtError::new("E_TYPE", at, "neg on non-number")),
            }
        }
        Op::ExactMinorUnits { scale } => {
            let v = lifted!(arg!(0));
            let (u, s) = v
                .num()
                .ok_or_else(|| RtError::new("E_TYPE", at, "not a number"))?;
            match rescale_exact(u, s, *scale) {
                Some(r) => Value::Int(chk(r, at)?),
                None if *scale < s => {
                    return Err(RtError::new(
                        "E_INEXACT",
                        at,
                        format!(
                            "{} is not exactly representable with {scale} fraction digits",
                            fmt_decimal(u, s)
                        ),
                    ));
                }
                None => return Err(ovf(at)),
            }
        }
        Op::FromMinorUnits { scale } => {
            let v = lifted!(arg!(0));
            let Value::Int(x) = v else {
                return Err(RtError::new("E_TYPE", at, "not an integer"));
            };
            Value::Dec {
                units: x,
                scale: *scale,
            }
        }
        Op::Rescale { scale, rounding } => {
            let v = lifted!(arg!(0));
            let (u, s) = v
                .num()
                .ok_or_else(|| RtError::new("E_TYPE", at, "not a number"))?;
            match rescale_round(u, s, *scale, *rounding) {
                Some(r) => Value::Dec {
                    units: chk(r, at)?,
                    scale: *scale,
                },
                None if *scale < s => {
                    return Err(RtError::new(
                        "E_INEXACT",
                        at,
                        format!("{} needs rounding", fmt_decimal(u, s)),
                    ));
                }
                None => return Err(ovf(at)),
            }
        }
        Op::ScaleRatio {
            numer,
            denom,
            scale,
            rounding,
        } => {
            if *denom <= 0 {
                return Err(RtError::new(
                    "E_INTERNAL",
                    at,
                    "ratio denominator must be positive",
                ));
            }
            let v = lifted!(arg!(0));
            let (u, s) = v
                .num()
                .ok_or_else(|| RtError::new("E_TYPE", at, "not a number"))?;
            let num = u
                .checked_mul(*numer as i128)
                .and_then(|x| x.checked_mul(pow10(*scale)?))
                .ok_or_else(|| ovf(at))?;
            let den = (*denom as i128)
                .checked_mul(pow10(s).ok_or_else(|| ovf(at))?)
                .ok_or_else(|| ovf(at))?;
            match div_round(num, den, *rounding) {
                Some(r) => Value::Dec {
                    units: chk(r, at)?,
                    scale: *scale,
                },
                None => {
                    return Err(RtError::new(
                        "E_INEXACT",
                        at,
                        "ratio conversion is not exact",
                    ));
                }
            }
        }
        Op::CastExact { to } => {
            let v = lifted!(arg!(0));
            let cerr = |m: String| RtError::new("E_CAST", at, m);
            let out = match (to, &v) {
                (Ty::Int { .. }, _) => {
                    let (u, s) = v.num().ok_or_else(|| cerr("not a number".into()))?;
                    Value::Int(rescale_exact(u, s, 0).ok_or_else(|| cerr("not an integer".into()))?)
                }
                (Ty::Decimal { scale, .. }, _) => {
                    let (u, s) = v.num().ok_or_else(|| cerr("not a number".into()))?;
                    Value::Dec {
                        units: rescale_exact(u, s, *scale)
                            .ok_or_else(|| cerr(format!("not exact at scale {scale}")))?,
                        scale: *scale,
                    }
                }
                _ => v.clone(),
            };
            check_value(&out, to, at).map_err(|e| cerr(e.message))?;
            out
        }
        Op::Concat => {
            let mut s = String::new();
            for i in 0..n.args.len() {
                match arg!(i) {
                    Value::Str(x) => s.push_str(&x),
                    other => return Err(absent(&other, at, "concat")),
                }
            }
            Value::Str(s)
        }
        Op::ParseInt => {
            let v = lifted!(arg!(0));
            let Value::Str(s) = v else {
                return Err(RtError::new("E_TYPE", at, "not a string"));
            };
            let digits = s.strip_prefix('-').unwrap_or(&s);
            if digits.is_empty() || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(RtError::new(
                    "E_PARSE",
                    at,
                    format!("'{s}' is not an integer"),
                ));
            }
            Value::Int(chk(
                s.parse::<i128>()
                    .map_err(|_| RtError::new("E_PARSE", at, "bad integer"))?,
                at,
            )?)
        }
        Op::ToString => {
            let v = lifted!(arg!(0));
            Value::Str(match v {
                Value::Int(x) => x.to_string(),
                Value::Dec { units, scale } => fmt_decimal(units, scale),
                Value::Str(s) => s,
                Value::Bool(b) => b.to_string(),
                _ => return Err(RtError::new("E_TYPE", at, "to_string on composite")),
            })
        }
        Op::TsDate { tz } => {
            let off = match tz {
                None => 0,
                Some(z) => parse_fixed_offset(z).ok_or_else(|| {
                    RtError::new("E_INTERNAL", at, format!("invalid ts_date offset '{z}'"))
                })?,
            };
            let v = lifted!(arg!(0));
            let Value::Str(s) = v else {
                return Err(RtError::new("E_TYPE", at, "not a timestamp"));
            };
            Value::Str(
                ts_to_date(&s, off)
                    .ok_or_else(|| RtError::new("E_PARSE", at, "invalid timestamp"))?,
            )
        }
        Op::Plugin {
            plugin,
            operation,
            digest,
        } => {
            let v = lifted!(arg!(0));
            let call = crate::plugin_op::PluginCall {
                plugin,
                operation,
                digest,
            };
            crate::plugin_op::eval(call, &v, &body(0)?.ty, &n.ty, at)?
        }
        Op::Len => {
            let v = lifted!(arg!(0));
            match v {
                Value::List(a) => Value::Int(a.len() as i128),
                _ => return Err(RtError::new("E_TYPE", at, "len on non-vector")),
            }
        }
        Op::Index { index } => {
            let v = lifted!(arg!(0));
            match v {
                Value::List(a) => a.get(*index as usize).cloned().ok_or_else(|| {
                    RtError::new(
                        "E_INDEX",
                        at,
                        format!("index {index} out of range (len {})", a.len()),
                    )
                })?,
                _ => return Err(RtError::new("E_TYPE", at, "index on non-vector")),
            }
        }
        Op::Vmap => {
            let v = lifted!(arg!(0));
            let Value::List(a) = v else {
                return Err(RtError::new("E_TYPE", at, "vmap on non-vector"));
            };
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                env.items.push(x);
                let r = eval(body(1)?, env);
                env.items.pop();
                let r = r?;
                if r.is_absent() {
                    return Err(absent(&r, at, "vmap body"));
                }
                out.push(r);
            }
            Value::List(out)
        }
        Op::Acc { depth } => env
            .items
            .get(*depth as usize)
            .cloned()
            .ok_or_else(|| RtError::new("E_INTERNAL", at, "acc out of scope"))?,
        Op::Split { sep, max_parts } => {
            let v = lifted!(arg!(0));
            let Value::Str(s) = v else {
                return Err(RtError::new("E_TYPE", at, "split on non-string"));
            };
            let parts: Vec<Value> = s
                .split(sep.as_str())
                .take(*max_parts as usize + 1)
                .map(|p| Value::Str(p.to_string()))
                .collect();
            if parts.len() > *max_parts as usize {
                return Err(RtError::new(
                    "E_SPLIT",
                    at,
                    format!("more than {max_parts} parts separated by {sep:?}"),
                ));
            }
            Value::List(parts)
        }
        Op::Filter { .. } => {
            let v = lifted!(arg!(0));
            let Value::List(a) = v else {
                return Err(RtError::new("E_TYPE", at, "filter on non-vector"));
            };
            let mut out = vec![];
            for x in a {
                env.items.push(x.clone());
                let r = eval(body(1)?, env);
                env.items.pop();
                match r? {
                    Value::Bool(true) => out.push(x),
                    Value::Bool(false) => {}
                    other => return Err(absent(&other, at, "filter predicate")),
                }
            }
            Value::List(out)
        }
        Op::Fold { .. } => {
            let v = lifted!(arg!(0));
            let Value::List(a) = v else {
                return Err(RtError::new("E_TYPE", at, "fold on non-vector"));
            };
            let mut acc = arg!(1);
            if acc.is_absent() {
                return Err(absent(&acc, at, "fold init"));
            }
            for x in a {
                env.items.push(x);
                env.items.push(acc);
                let r = eval(body(2)?, env);
                env.items.pop();
                env.items.pop();
                acc = r?;
                if acc.is_absent() {
                    return Err(absent(&acc, at, "fold body"));
                }
            }
            acc
        }
        Op::Join {
            left_key,
            right_key,
            max_matches,
            keep_unmatched,
            ..
        } => {
            let l = lifted!(arg!(0));
            let r = lifted!(arg!(1));
            let (Value::List(ls), Value::List(rs)) = (l, r) else {
                return Err(RtError::new("E_TYPE", at, "join on non-vectors"));
            };
            if ls.len().saturating_mul(rs.len()) > MAX_JOIN_COMPARISONS {
                return Err(RtError::new(
                    "E_LIMIT",
                    at,
                    format!(
                        "join of {} by {} items exceeds {MAX_JOIN_COMPARISONS} key comparisons",
                        ls.len(),
                        rs.len()
                    ),
                ));
            }
            let rkeys = rs
                .iter()
                .map(|x| join_key(x, right_key, at, "right join key"))
                .collect::<Result<Vec<_>, _>>()?;
            let mut out = vec![];
            for x in ls {
                let k = join_key(&x, left_key, at, "left join key")?;
                let hits: Vec<&Value> = rs
                    .iter()
                    .zip(&rkeys)
                    .filter(|(_, rk)| val_eq(&k, rk))
                    .map(|(y, _)| y)
                    .collect();
                if hits.len() > *max_matches as usize {
                    return Err(RtError::new(
                        "E_JOIN_BOUND",
                        at,
                        format!(
                            "a left item has {} matches; the declared bound is {max_matches}",
                            hits.len()
                        ),
                    ));
                }
                if out.len() + hits.len() >= MAX_JOIN_ITEMS {
                    return Err(RtError::new(
                        "E_LIMIT",
                        at,
                        format!("join result reaches {MAX_JOIN_ITEMS} items"),
                    ));
                }
                if hits.is_empty() && *keep_unmatched {
                    out.push(Value::Rec(BTreeMap::from([(
                        "left".to_string(),
                        x.clone(),
                    )])));
                }
                for y in hits {
                    out.push(Value::Rec(BTreeMap::from([
                        ("left".to_string(), x.clone()),
                        ("right".to_string(), y.clone()),
                    ])));
                }
            }
            Value::List(out)
        }
        Op::Lookup { key } => {
            let v = lifted!(arg!(0));
            let Value::List(items) = v else {
                return Err(RtError::new("E_TYPE", at, "lookup on non-vector"));
            };
            let find = arg!(1);
            if find.is_absent() {
                return Err(absent(&find, at, "lookup key"));
            }
            let mut found: Option<Value> = None;
            for x in items {
                let k = join_key(&x, key, at, "lookup item key")?;
                if val_eq(&k, &find) {
                    if found.is_some() {
                        return Err(RtError::new(
                            "E_JOIN_BOUND",
                            at,
                            "the lookup key matches more than one item; the declared bound is 1",
                        ));
                    }
                    found = Some(x);
                }
            }
            found.unwrap_or(Value::Missing)
        }
        Op::MatchTag {
            discriminator,
            tags,
            has_default,
        } => {
            let v = lifted!(arg!(0));
            let Value::Rec(m) = &v else {
                return Err(RtError::new("E_TYPE", at, "match_tag on non-record"));
            };
            let Some(Value::Str(tag)) = m.get(discriminator) else {
                return Err(RtError::new(
                    "E_TYPE",
                    at,
                    format!("discriminator '{discriminator}' missing or not a string"),
                ));
            };
            let idx = match tags.iter().position(|t| t == tag) {
                Some(i) => 1 + i,
                None if *has_default => 1 + tags.len(),
                None => {
                    return Err(RtError::new(
                        "E_ENUM_UNCOVERED",
                        at,
                        format!("tag '{tag}' has no case"),
                    ));
                }
            };
            env.items.push(v);
            let r = eval(body(idx)?, env);
            env.items.pop();
            r?
        }
        Op::Tagged {
            discriminator,
            tag,
            names,
        } => {
            let mut m = BTreeMap::new();
            m.insert(discriminator.clone(), Value::Str(tag.clone()));
            for (i, k) in names.iter().enumerate() {
                let v = arg!(i);
                if v != Value::Missing {
                    m.insert(k.clone(), v);
                }
            }
            Value::Rec(m)
        }
    })
}

/// Resource limits of one `join` evaluation (`E_LIMIT` beyond them): the declared bound is per
/// left item, so the total work and the size of the result are bounded separately.
pub const MAX_JOIN_COMPARISONS: usize = 10_000_000;
pub const MAX_JOIN_ITEMS: usize = 100_000;

/// Key of a `join`/`lookup` item: absent keys are typed errors, never matched silently.
fn join_key(item: &Value, path: &[String], at: &str, what: &str) -> Result<Value, RtError> {
    let k = match item {
        Value::Rec(_) => item.at_path(path),
        Value::Null => Value::Null,
        _ => {
            return Err(RtError::new(
                "E_TYPE",
                at,
                format!("{what}: item is not a record"),
            ));
        }
    };
    if k.is_absent() {
        return Err(absent(&k, at, what));
    }
    Ok(k)
}

/// Evaluate a set of outputs into a record value (fields evaluated in canonical order).
pub fn run_outputs(
    outputs: &[Output],
    input: &Value,
    complement: Option<&Value>,
) -> Result<Value, RtError> {
    let mut env = Env {
        input,
        complement,
        items: vec![],
    };
    let mut m = BTreeMap::new();
    for o in outputs {
        let v = eval(&o.node, &mut env)?;
        if v != Value::Missing {
            m.insert(o.name.clone(), v);
        }
    }
    Ok(Value::Rec(m))
}

/// Forward transform on an already domain-checked value; checks target validity.
pub fn forward_value(ir: &TransformIr, input: &Value) -> Result<Value, RtError> {
    let out = run_outputs(&ir.outputs, input, None)?;
    check_value(&out, &ir.target, "")?;
    Ok(out)
}

/// Full runtime path: JSON in -> domain guard -> transform -> target validation -> JSON out.
pub fn forward_json(
    ir: &TransformIr,
    input: &serde_json::Value,
) -> Result<serde_json::Value, RtError> {
    let v = from_json_typed(input, &ir.source, "")?;
    let out = forward_value(ir, &v)?;
    Ok(to_json_typed(&out, &ir.target))
}

/// Inverse transform on a target value (bijective mode) or put (lens mode, with complement values).
pub fn backward_value(
    ir: &TransformIr,
    target: &Value,
    complement: Option<&Value>,
) -> Result<Value, RtError> {
    // Defence in depth (CL-FR-16, spec 8.1): only bijective and lens mappings have inverse
    // obligations, so an inverse in an IR of any other mode is never used.
    let inv = match (&ir.inverse, ir.mode) {
        (Some(inv), Mode::Bijective | Mode::Lens) => inv,
        _ => {
            return Err(RtError::new(
                "E_NO_INVERSE",
                "/inverse",
                "mapping has no verified inverse",
            ));
        }
    };
    let out = run_outputs(inv, target, complement)?;
    check_value(&out, &ir.source, "")
        .map_err(|e| RtError::new("E_INVERSE_DOMAIN", &e.at, e.message))?;
    Ok(out)
}

/// Inverse of a bijective mapping. For a lens (an IR with a retained complement) a raw
/// complement is never accepted: it would not be bound to the entity, mapping revision,
/// version or integrity hash (§8.4). Use [`lens_put`] / [`lens_put_json`] with a snapshot.
pub fn backward_json(
    ir: &TransformIr,
    target: &serde_json::Value,
    complement: Option<&serde_json::Value>,
) -> Result<serde_json::Value, RtError> {
    if ir.complement.is_some() {
        return Err(RtError::new(
            "E_COMPLEMENT_UNBOUND",
            "/complement",
            "lens put requires a complement snapshot bound to entity, mapping revision and version (use lens_put)",
        ));
    }
    backward_json_raw(ir, target, complement)
}

fn backward_json_raw(
    ir: &TransformIr,
    target: &serde_json::Value,
    complement: Option<&serde_json::Value>,
) -> Result<serde_json::Value, RtError> {
    let t = from_json_typed(target, &ir.target, "")?;
    let c = match (complement, &ir.complement) {
        (Some(cj), Some(ci)) => Some(from_json_typed(cj, &ci.ty, "complement")?),
        (None, Some(_)) => {
            return Err(RtError::new(
                "E_COMPLEMENT_MISSING",
                "/complement",
                "lens put requires the retained complement",
            ));
        }
        _ => None,
    };
    let out = backward_value(ir, &t, c.as_ref())?;
    Ok(to_json_typed(&out, &ir.source))
}

/// Complement projection of a source value.
pub fn complement_value(ir: &TransformIr, source: &Value) -> Option<Value> {
    let c = ir.complement.as_ref()?;
    let mut out = Value::Rec(BTreeMap::new());
    for p in &c.fields {
        out.set_path(p, source.at_path(p));
    }
    Some(out)
}

/// Complements exist only in lens mode (CL-FR-17): any other IR has no lens operations,
/// whatever it carries.
fn lens_only(ir: &TransformIr) -> Result<(), RtError> {
    if ir.mode != Mode::Lens || ir.complement.is_none() {
        return Err(RtError::new(
            "E_NO_COMPLEMENT",
            "/complement",
            "mapping is not a lens with a retained complement",
        ));
    }
    Ok(())
}

/// A complement snapshot bound to mapping revision, entity key and version (§8.4).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ComplementSnapshot {
    pub ir_digest: String,
    pub key: serde_json::Value,
    pub version: u64,
    pub created_at: i64,
    pub values: serde_json::Value,
    pub hash: String,
}

fn snapshot_hash(
    ir_digest: &str,
    key: &serde_json::Value,
    version: u64,
    created_at: i64,
    values: &serde_json::Value,
) -> String {
    let j = serde_json::json!({"ir": ir_digest, "key": key, "version": version, "createdAt": created_at, "values": values});
    crate::digest::sha256(crate::value::canonical_json(&j).as_bytes())
}

/// `get` with complement update plan: returns (view, snapshot). The runtime never writes a
/// store itself; the caller's policy decides whether to persist the snapshot.
pub fn lens_get(
    ir: &TransformIr,
    source: &serde_json::Value,
    version: u64,
    created_at: i64,
) -> Result<(serde_json::Value, ComplementSnapshot), RtError> {
    lens_only(ir)?;
    let ir_digest = ir.digest();
    let v = from_json_typed(source, &ir.source, "")?;
    let view = forward_value(ir, &v)?;
    let c = complement_value(ir, &v).ok_or_else(|| {
        RtError::new(
            "E_NO_COMPLEMENT",
            "/complement",
            "mapping has no complement",
        )
    })?;
    let key = match ir.complement.as_ref().and_then(|c| c.key.as_ref()) {
        Some(k) => v.at_path(k).to_json(),
        None => serde_json::Value::Null,
    };
    let values = to_json_typed(&c, &ir.complement.as_ref().expect("complement").ty);
    let hash = snapshot_hash(&ir_digest, &key, version, created_at, &values);
    Ok((
        to_json_typed(&view, &ir.target),
        ComplementSnapshot {
            ir_digest,
            key,
            version,
            created_at,
            values,
            hash,
        },
    ))
}

/// `put`: rebuild a source from an updated view and the retained complement. Fails closed on
/// missing, tampered, stale (other mapping revision / version) or expired complements.
pub fn lens_put(
    ir: &TransformIr,
    snap: Option<&ComplementSnapshot>,
    view: &serde_json::Value,
    expected_version: Option<u64>,
    now: Option<i64>,
) -> Result<serde_json::Value, RtError> {
    lens_only(ir)?;
    let Some(s) = snap else {
        return Err(RtError::new(
            "E_COMPLEMENT_MISSING",
            "/complement",
            "no complement snapshot; cannot reconstruct",
        ));
    };
    if s.ir_digest != ir.digest() {
        return Err(RtError::new(
            "E_COMPLEMENT_STALE",
            "/complement",
            "snapshot belongs to another mapping revision",
        ));
    }
    if snapshot_hash(&s.ir_digest, &s.key, s.version, s.created_at, &s.values) != s.hash {
        return Err(RtError::new(
            "E_COMPLEMENT_TAMPERED",
            "/complement",
            "snapshot integrity hash mismatch",
        ));
    }
    if let Some(ev) = expected_version
        && ev != s.version
    {
        return Err(RtError::new(
            "E_COMPLEMENT_STALE",
            "/complement",
            format!("snapshot version {} != expected {ev}", s.version),
        ));
    }
    // A declared TTL is always enforced: without the current time the snapshot's age cannot
    // be checked, so `put` fails closed instead of skipping expiry.
    let ttl = ir.complement.as_ref().and_then(|c| c.ttl_seconds);
    if let (Some(_), None) = (ttl, now) {
        return Err(RtError::new(
            "E_INPUT",
            "/now",
            "now is required: the complement declares ttlSeconds",
        ));
    }
    if let (Some(ttl), Some(now)) = (ttl, now)
        && now as i128 - s.created_at as i128 > ttl as i128
    {
        return Err(RtError::new(
            "E_COMPLEMENT_EXPIRED",
            "/complement",
            "snapshot exceeded its retention TTL",
        ));
    }
    let out = backward_json_raw(ir, view, Some(&s.values))?;
    if let Some(k) = ir.complement.as_ref().and_then(|c| c.key.as_ref()) {
        let got = out
            .pointer(&format!("/{}", k.join("/")))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if crate::value::canonical_json(&got) != crate::value::canonical_json(&s.key) {
            return Err(RtError::new(
                "E_COMPLEMENT_STALE",
                "/complement",
                "snapshot is bound to a different entity key",
            ));
        }
    }
    Ok(out)
}

fn field<'j>(p: &'j serde_json::Value, k: &str) -> Option<&'j serde_json::Value> {
    p.get(k).filter(|v| !v.is_null())
}

fn opt_int<T: serde::de::DeserializeOwned>(
    p: &serde_json::Value,
    k: &str,
) -> Result<Option<T>, RtError> {
    field(p, k)
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| RtError::new("E_INPUT", &format!("/{k}"), e.to_string()))
}

/// JSON envelope of [`lens_get`] (WASM ABI `cl_lens_get`):
/// `{"source", "version", "createdAt"}` -> `{"view", "snapshot"}`. The snapshot is returned
/// as an opaque canonical JSON string so that host languages cannot alter its numbers
/// (e.g. decimals) on the way back to [`lens_put_json`].
pub fn lens_get_json(
    ir: &TransformIr,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, RtError> {
    let src = field(payload, "source")
        .ok_or_else(|| RtError::new("E_INPUT", "/source", "source is required"))?;
    let version: u64 = opt_int(payload, "version")?
        .ok_or_else(|| RtError::new("E_INPUT", "/version", "version is required"))?;
    let created_at: i64 = opt_int(payload, "createdAt")?
        .ok_or_else(|| RtError::new("E_INPUT", "/createdAt", "createdAt is required"))?;
    let (view, snap) = lens_get(ir, src, version, created_at)?;
    let token = crate::value::canonical_json(&serde_json::to_value(&snap).expect("snapshot"));
    Ok(serde_json::json!({"view": view, "snapshot": token}))
}

/// JSON envelope of [`lens_put`] (WASM ABI `cl_lens_put`):
/// `{"view", "snapshot", "expectedVersion"?, "now"?}` -> source. `snapshot` is the token
/// returned by [`lens_get_json`] (or the snapshot object itself). `now` (Unix seconds, the
/// unit of `createdAt` and `ttlSeconds`) is required when the complement declares a TTL.
pub fn lens_put_json(
    ir: &TransformIr,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, RtError> {
    let view = field(payload, "view")
        .ok_or_else(|| RtError::new("E_INPUT", "/view", "view is required"))?;
    let snap: Option<ComplementSnapshot> = field(payload, "snapshot")
        .map(|v| match v {
            serde_json::Value::String(t) => serde_json::from_str(t),
            other => serde_json::from_value(other.clone()),
        })
        .transpose()
        .map_err(|e| {
            RtError::new(
                "E_COMPLEMENT_INVALID",
                "/snapshot",
                format!("malformed complement snapshot: {e}"),
            )
        })?;
    let expected: Option<u64> = opt_int(payload, "expectedVersion")?;
    let now: Option<i64> = opt_int(payload, "now")?;
    lens_put(ir, snap.as_ref(), view, expected, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_dates() {
        assert_eq!(
            ts_to_utc_date("2024-03-10T23:30:00-02:00").as_deref(),
            Some("2024-03-11")
        );
        assert_eq!(
            ts_to_utc_date("2024-03-11T01:30:00+03:00").as_deref(),
            Some("2024-03-10")
        );
        assert_eq!(
            ts_to_utc_date("2000-02-29T00:00:00Z").as_deref(),
            Some("2000-02-29")
        );
        assert_eq!(ts_to_utc_date("bad"), None);
    }
    #[test]
    fn equality_is_numeric() {
        assert!(val_eq(
            &Value::Int(1),
            &Value::Dec {
                units: 100,
                scale: 2
            }
        ));
        assert!(!val_eq(&Value::Missing, &Value::Null));
        // Mixed scales whose common scale overflows i128 must not panic.
        let big = Value::Int(1_000_000_000_000);
        let tiny = Value::Dec {
            units: 1,
            scale: 30,
        };
        assert!(!val_eq(&big, &tiny));
        use std::cmp::Ordering::*;
        assert_eq!(num_cmp((i64::MAX as i128, 0), (1, 36)), Greater);
        assert_eq!(num_cmp((i64::MIN as i128, 0), (1, 36)), Less);
        assert_eq!(num_cmp((0, 0), (1, 36)), Less);
        assert_eq!(num_cmp((-1, 36), (0, 0)), Less);
        assert_eq!(num_cmp((5, 1), (50, 2)), Equal);
        assert_eq!(num_cmp((-5, 1), (-49, 2)), Less);
        assert_eq!(num_cmp((-5, 1), (-51, 2)), Greater);
        assert_eq!(num_cmp((7, 0), (7_000_000_000_000_000_000, 18)), Equal);
        assert!(!val_eq(&Value::Str("007".into()), &Value::Str("7".into())));
    }
}
