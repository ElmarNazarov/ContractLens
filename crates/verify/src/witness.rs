//! Decoding solver models into concrete values (witness candidates). A decoded witness is a
//! *candidate* only: the verifier re-runs it through the reference interpreter before it may
//! be reported as COUNTEREXAMPLE (CL-FR-20).
use crate::smt::{Slot, StrTable, Sv, TS_LEN, TS_MAX_LEN, item_ty};
use crate::solver::Sexp;
use contractlens_core::schema::{Ty, charset_matches, pattern_matches};
use contractlens_core::value::Value;
use std::collections::BTreeMap;

/// Variables of a declared slot that the model must provide.
pub fn terms_of(slot: &Slot, ty: &Ty, out: &mut Vec<String>) {
    for t in [&slot.pres, &slot.null] {
        if t.starts_with('v') && !out.contains(t) {
            out.push(t.clone());
        }
    }
    terms_v(&slot.v, ty, out);
}

fn terms_v(v: &Sv, ty: &Ty, out: &mut Vec<String>) {
    match (v, ty) {
        (Sv::B(t), _) | (Sv::N { t, .. }, _) => {
            if t.starts_with('v') && !out.contains(t) {
                out.push(t.clone());
            }
        }
        (Sv::S { id, len }, _) => {
            for t in [id, len] {
                if !out.contains(t) {
                    out.push(t.clone());
                }
            }
        }
        (Sv::Rec(m), Ty::Record { fields, .. }) => {
            for f in fields {
                if let Some(s) = m.get(&f.name) {
                    terms_of(s, &f.ty, out);
                }
            }
        }
        (Sv::Vec { len, items }, Ty::Vector { item, .. }) => {
            if !out.contains(len) {
                out.push(len.clone());
            }
            let (item, _) = item_ty(item);
            for i in items {
                terms_of(i, item, out);
            }
        }
        (Sv::Union { id, cases, .. }, Ty::TaggedUnion { cases: ct, .. }) => {
            if !out.contains(id) {
                out.push(id.clone());
            }
            for c in cases {
                if let Some(Ty::Record { fields, .. }) =
                    ct.iter().find(|x| x.tag == c.tag).map(|x| &x.ty)
                {
                    for f in fields {
                        if let Some(s) = c.fields.get(&f.name) {
                            terms_of(s, &f.ty, out);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

pub struct Model<'a> {
    pub vals: BTreeMap<String, Sexp>,
    pub strings: &'a StrTable,
}

/// Longest string or vector a decoded witness may have. A model that asks for more is treated
/// as undecodable (CL-NFR-06) instead of allocating it: legal values of that size are far
/// outside what the proof profile bounds, and a free string without `maxLength` is the only way
/// to get there.
pub const MAX_DECODED_LEN: i128 = 1 << 16;

impl<'a> Model<'a> {
    pub fn new(terms: &[String], vals: Vec<Sexp>, strings: &'a StrTable) -> Self {
        Model {
            vals: terms.iter().cloned().zip(vals).collect(),
            strings,
        }
    }

    /// A boolean term: a constant or a model entry that is a boolean atom. Anything else (a
    /// missing entry, a number, an expression) is undecodable, never `false` by default.
    fn b(&self, t: &str) -> Result<bool, String> {
        match t {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => match self.vals.get(t) {
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| format!("'{t}' is not a boolean in the model")),
                None => Err(format!("the model has no value for '{t}'")),
            },
        }
    }

    /// An integer term: an integer constant or a model entry that is an integer atom (or its
    /// negation) within i128. Rationals, other expressions and missing entries are undecodable.
    fn i(&self, t: &str) -> Result<i128, String> {
        if let Some(c) = crate::solver::parse_sexps(t)
            .and_then(|v| v.into_iter().next())
            .and_then(|s| s.as_int())
        {
            return Ok(c);
        }
        match self.vals.get(t) {
            Some(v) => v
                .as_int()
                .ok_or_else(|| format!("'{t}' is not an integer within range in the model")),
            None => Err(format!("the model has no value for '{t}'")),
        }
    }

    fn len(&self, t: &str, cap: i128) -> Result<usize, String> {
        let n = self.i(t)?;
        if !(0..=cap).contains(&n) {
            return Err(format!("length {n} of '{t}' is outside 0..={cap}"));
        }
        Ok(n as usize)
    }

    /// Decode a declared slot into a concrete value. `Err` means the model cannot be turned into
    /// a value faithfully (CL-NFR-06): the obligation is then UNKNOWN, never a counterexample
    /// built from substituted defaults.
    pub fn decode(&self, s: &Slot, ty: &Ty) -> Result<Value, String> {
        if !self.b(&s.pres)? {
            return Ok(Value::Missing);
        }
        if self.b(&s.null)? {
            return Ok(Value::Null);
        }
        self.decode_v(&s.v, ty)
    }

    fn decode_v(&self, v: &Sv, ty: &Ty) -> Result<Value, String> {
        Ok(match (v, ty) {
            (Sv::B(t), Ty::Bool) => Value::Bool(self.b(t)?),
            (Sv::N { t, .. }, Ty::Int { .. }) => Value::Int(self.i(t)?),
            (Sv::N { t, scale }, Ty::Decimal { .. }) => Value::Dec {
                units: self.i(t)?,
                scale: *scale,
            },
            (
                Sv::S { id, len },
                Ty::Enum { .. }
                | Ty::String { .. }
                | Ty::Identifier { .. }
                | Ty::Timestamp { .. }
                | Ty::Date,
            ) => {
                let id = self.i(id)?;
                if id < 0 {
                    return Err(format!("string id {id} is negative"));
                }
                let len = self.len(len, MAX_DECODED_LEN)?;
                Value::Str(self.string_for(id, len, ty))
            }
            (Sv::Rec(m), Ty::Record { fields, .. }) => {
                let mut out = BTreeMap::new();
                for f in fields {
                    if let Some(s) = m.get(&f.name) {
                        let x = self.decode(s, &f.ty)?;
                        if x != Value::Missing {
                            out.insert(f.name.clone(), x);
                        }
                    }
                }
                Value::Rec(out)
            }
            (Sv::Vec { len, items }, Ty::Vector { item, .. }) => {
                let n = self.len(len, items.len() as i128)?;
                let (item, _) = item_ty(item);
                Value::List(
                    items[..n]
                        .iter()
                        .map(|s| self.decode(s, item))
                        .collect::<Result<_, _>>()?,
                )
            }
            (
                Sv::Union { id, cases, .. },
                Ty::TaggedUnion {
                    discriminator,
                    cases: ct,
                },
            ) => {
                let id = self.i(id)?;
                let active = cases.iter().find(|c| c.tid.parse() == Ok(id));
                let Some((c, t)) =
                    active.and_then(|c| Some((c, &ct.iter().find(|x| x.tag == c.tag)?.ty)))
                else {
                    return Err(format!("no case of the tagged union has tag id {id}"));
                };
                let mut v = self.decode_v(&Sv::Rec(c.fields.clone()), t)?;
                if let Value::Rec(m) = &mut v {
                    m.insert(discriminator.clone(), Value::Str(c.tag.clone()));
                }
                v
            }
            (_, t) => {
                return Err(format!(
                    "the model value does not have the shape of a {}",
                    t.kind_name()
                ));
            }
        })
    }

    /// Concrete string for a string id: literal-table entries are themselves, free ids are
    /// distinct generated strings of the modelled length that avoid every literal.
    pub fn string_for(&self, id: i128, len: usize, ty: &Ty) -> String {
        let k = self.strings.k() as i128;
        if (0..k).contains(&id) {
            return self.strings.lits[id as usize].clone();
        }
        let n = (id - k).max(0) as u128;
        match ty {
            Ty::Date => date_for(n),
            Ty::Timestamp { .. } => ts_with_len(n, len),
            _ => {
                let pattern = match ty {
                    Ty::String { pattern, .. } | Ty::Identifier { pattern, .. } => pattern.clone(),
                    _ => None,
                };
                let charset = match ty {
                    Ty::String { charset, .. } => charset.clone(),
                    _ => None,
                };
                let mut cands = vec![];
                for alphabet in [ALPHA_LOWER, DIGITS, ALPHA_UPPER, ALNUM] {
                    for salt in 0..4u128 {
                        cands.push(encode(n.wrapping_mul(4).wrapping_add(salt), len, alphabet));
                    }
                }
                cands
                    .iter()
                    .find(|c| {
                        !self.strings.lits.contains(c)
                            && pattern
                                .as_ref()
                                .is_none_or(|p| pattern_matches(p, c).unwrap_or(false))
                            && charset
                                .as_ref()
                                .is_none_or(|p| charset_matches(p, c).unwrap_or(false))
                    })
                    .cloned()
                    .unwrap_or_else(|| cands[0].clone())
            }
        }
    }
}

const ALPHA_LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const ALPHA_UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Bijective-enough encoding of `n` into exactly `len` characters (most significant first).
fn encode(mut n: u128, len: usize, alphabet: &[u8]) -> String {
    let b = alphabet.len() as u128;
    let mut out = vec![alphabet[0]; len];
    for slot in out.iter_mut().rev() {
        *slot = alphabet[(n % b) as usize];
        n /= b;
    }
    String::from_utf8(out).expect("ascii")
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

/// 2000-01-01 + n days.
pub fn date_for(n: u128) -> String {
    let (y, m, d) = civil_from_days(10957 + (n % 2_000_000) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 2000-01-01T00:00:00Z + n seconds (canonical UTC form, length `TS_LEN`).
pub fn ts_for(n: u128) -> String {
    let secs = (n % 200_000_000_000) as i64;
    let (y, m, d) = civil_from_days(10957 + secs / 86400);
    let r = secs % 86400;
    let s = format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        r / 3600,
        r % 3600 / 60,
        r % 60
    );
    debug_assert_eq!(s.len(), TS_LEN);
    s
}

/// A timestamp of exactly `len` characters for `n` (same instant form as `ts_for`): a fraction
/// of seconds and/or a `+00:00` offset pad the canonical form. Length 21 (and lengths outside
/// `TS_LEN..=TS_MAX_LEN`) has no RFC 3339 form; the canonical form is returned and the
/// interpreter then rejects the spurious model.
pub fn ts_with_len(n: u128, len: usize) -> String {
    let base = ts_for(n);
    let stem = &base[..TS_LEN - 1];
    match len {
        25 => format!("{stem}+00:00"),
        22..=24 | 26 => format!("{stem}.{}Z", "0".repeat(len - 21)),
        27..=TS_MAX_LEN => format!("{stem}.{}+00:00", "0".repeat(len - 26)),
        _ => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::parse_sexps;

    fn atom(s: &str) -> Sexp {
        parse_sexps(s).unwrap().into_iter().next().unwrap()
    }

    fn slot(v: Sv) -> Slot {
        Slot {
            pres: "true".into(),
            null: "false".into(),
            v,
        }
    }

    /// CL-NFR-06: a model value that is not what the term's sort requires (a rational for an
    /// integer, a number for a boolean, a missing entry, an out-of-range length) is undecodable;
    /// it is never replaced by a default.
    #[test]
    fn undecodable_models_are_errors_not_defaults() {
        let strings = StrTable::new();
        let int_ty = Ty::Int {
            min: None,
            max: None,
        };
        let n = |t: &str| {
            slot(Sv::N {
                t: t.into(),
                scale: 0,
            })
        };
        let m = Model::new(&["v0".into()], vec![atom("(/ 1 2)")], &strings);
        assert!(m.decode(&n("v0"), &int_ty).is_err());
        let m = Model::new(&["v0".into()], vec![atom("(- 7)")], &strings);
        assert_eq!(m.decode(&n("v0"), &int_ty), Ok(Value::Int(-7)));
        let m = Model::new(&[], vec![], &strings);
        assert!(m.decode(&n("v0"), &int_ty).is_err(), "missing entry");
        let big = format!("{}0", i128::MAX);
        let m = Model::new(&["v0".into()], vec![atom(&big)], &strings);
        assert!(m.decode(&n("v0"), &int_ty).is_err(), "beyond i128");
        let m = Model::new(&["v0".into()], vec![atom("3")], &strings);
        assert!(m.decode(&slot(Sv::B("v0".into())), &Ty::Bool).is_err());
        let b = Slot {
            pres: "v1".into(),
            null: "false".into(),
            v: Sv::B("v0".into()),
        };
        let m = Model::new(
            &["v0".into(), "v1".into()],
            vec![atom("true"), atom("1")],
            &strings,
        );
        assert!(
            m.decode(&b, &Ty::Bool).is_err(),
            "presence flag not boolean"
        );
        // Shape mismatch: a number where the type is a string.
        let m = Model::new(&["v0".into()], vec![atom("3")], &strings);
        assert!(m.decode(&n("v0"), &Ty::Bool).is_err());
        // A string longer than the sanity cap is not allocated.
        let s = slot(Sv::S {
            id: "v0".into(),
            len: "(slen v0)".into(),
        });
        let st = Ty::String {
            min_len: 0,
            max_len: None,
            pattern: None,
            format: None,
            charset: None,
        };
        let m = Model::new(
            &["v0".into(), "(slen v0)".into()],
            vec![atom("5"), atom(&(MAX_DECODED_LEN + 1).to_string())],
            &strings,
        );
        assert!(m.decode(&s, &st).is_err());
        let m = Model::new(
            &["v0".into(), "(slen v0)".into()],
            vec![atom("5"), atom("3")],
            &strings,
        );
        assert_eq!(
            m.decode(&s, &st)
                .map(|v| matches!(v, Value::Str(ref x) if x.len() == 3)),
            Ok(true)
        );
        // A vector length outside the unrolled items is undecodable.
        let vt = Ty::Vector {
            item: Box::new(Ty::Bool),
            min_len: 0,
            max_len: None,
            unique: false,
        };
        let vs = slot(Sv::Vec {
            len: "v1".into(),
            items: vec![slot(Sv::B("v2".into()))],
        });
        let m = Model::new(
            &["v1".into(), "v2".into()],
            vec![atom("2"), atom("true")],
            &strings,
        );
        assert!(m.decode(&vs, &vt).is_err());
    }

    #[test]
    fn padded_timestamps_are_legal_and_of_the_requested_length() {
        for len in (TS_LEN..=TS_MAX_LEN).filter(|l| *l != TS_LEN + 1) {
            for n in [0u128, 86_399, 1_234_567_890] {
                let t = ts_with_len(n, len);
                assert_eq!(t.len(), len, "{t}");
                assert!(Ty::timestamp().check_string(&t).is_ok(), "{t}");
            }
        }
    }
}
