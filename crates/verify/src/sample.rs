//! Deterministic, boundary-biased value generator for empirical fallback testing (CL-FR-21).
//! Generated values are filtered through the domain guard, so every sample is a legal input.
use crate::smt::ts_lengths;
use crate::witness::{date_for, ts_with_len};
use contractlens_core::decimal::{I64_MAX, I64_MIN, pow10};
use contractlens_core::schema::{Ty, charset_matches, pattern_matches};
use contractlens_core::value::{Value, check_value};
use std::collections::BTreeMap;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    pub fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    fn range(&mut self, lo: i128, hi: i128) -> i128 {
        if hi <= lo {
            return lo;
        }
        let span = (hi - lo) as u128;
        let r = ((self.next() as u128) << 64 | self.next() as u128) % (span + 1);
        lo + r as i128
    }
}

pub struct Gen<'a> {
    pub rng: Rng,
    /// String literals of the mapping (enum cases, comparison constants): sampled preferentially.
    pub literals: &'a [String],
}

impl<'a> Gen<'a> {
    fn core(&mut self) -> Core<'_> {
        Core {
            rng: &mut self.rng,
            literals: self.literals,
            numbers: &[],
            beyond: None,
        }
    }

    pub fn value(&mut self, ty: &Ty, depth: u32) -> Value {
        self.core().value(ty, depth)
    }

    /// A legal input of `ty`, or None if none was found within the attempt budget.
    pub fn sample(&mut self, ty: &Ty) -> Option<Value> {
        self.core().sample(ty)
    }
}

/// A generator guided by the mapping (CL-FR-23, spec §8.2 "branch/counterexample-guided
/// seeds"): besides string literals it prefers the numeric constants of the mapping and their
/// neighbours (`c - 1`, `c`, `c + 1` in units of the field's scale), so a branch such as
/// `amount > 1000000` is reached. With `beyond` set, vectors are drawn longer than the proof
/// profile bound where the schema allows it, to test the part a narrowed proof does not cover.
pub struct SeededGen<'a> {
    pub rng: Rng,
    pub literals: &'a [String],
    /// Exact numeric constants of the mapping as (units, scale).
    pub numbers: &'a [(i128, u32)],
    /// Draw vector lengths above this bound (when the schema allows longer vectors).
    pub beyond: Option<u32>,
}

impl<'a> SeededGen<'a> {
    fn core(&mut self) -> Core<'_> {
        Core {
            rng: &mut self.rng,
            literals: self.literals,
            numbers: self.numbers,
            beyond: self.beyond,
        }
    }

    pub fn value(&mut self, ty: &Ty) -> Value {
        self.core().value(ty, 0)
    }

    /// A legal value of `ty`, or None if none was found within the attempt budget.
    pub fn sample(&mut self, ty: &Ty) -> Option<Value> {
        self.core().sample(ty)
    }
}

struct Core<'g> {
    rng: &'g mut Rng,
    literals: &'g [String],
    numbers: &'g [(i128, u32)],
    beyond: Option<u32>,
}

impl Core<'_> {
    /// Seeds for a numeric field at `scale`: every mapping constant that is exact at that scale,
    /// and its neighbours one unit of the field's scale away.
    fn seeds(&self, scale: u32) -> Vec<i128> {
        let mut out = vec![];
        for (u, s) in self.numbers {
            let at = if *s <= scale {
                pow10(scale - s).and_then(|k| u.checked_mul(k))
            } else {
                pow10(s - scale).and_then(|k| (u % k == 0).then(|| u / k))
            };
            if let Some(c) = at {
                out.extend([c.saturating_sub(1), c, c.saturating_add(1)]);
            }
        }
        out
    }

    fn int_in(&mut self, lo: i128, hi: i128, scale: u32) -> i128 {
        let seeds = self.seeds(scale);
        if !seeds.is_empty() && self.rng.chance(35) {
            let c = seeds[self.rng.below(seeds.len() as u64) as usize];
            if (lo..=hi).contains(&c) {
                return c;
            }
        }
        let picks = [lo, hi, 0, 1, -1, lo.saturating_add(1), hi.saturating_sub(1)];
        if self.rng.chance(45) {
            let c = picks[self.rng.below(picks.len() as u64) as usize];
            if (lo..=hi).contains(&c) {
                return c;
            }
        }
        if self.rng.chance(50) {
            // small magnitudes are where rounding/collision effects show
            let s = self.rng.range(-1000, 1000);
            if (lo..=hi).contains(&s) {
                return s;
            }
        }
        self.rng.range(lo, hi)
    }

    fn string(
        &mut self,
        min: u32,
        max: Option<u32>,
        pattern: Option<&String>,
        charset: Option<&String>,
    ) -> String {
        // Characters of the declared alphabet among printable ASCII and a few others.
        let allowed: Option<Vec<char>> = charset.map(|cs| {
            (' '..='~')
                .chain(['\u{e9}', '\u{416}', '\u{65e5}', '\t', '\n'])
                .filter(|c| charset_matches(cs, &c.to_string()).unwrap_or(false))
                .collect()
        });
        let max = max.unwrap_or(min.max(12)).min(64);
        for _ in 0..20 {
            let s = if !self.literals.is_empty() && self.rng.chance(40) {
                self.literals[self.rng.below(self.literals.len() as u64) as usize].clone()
            } else if let Some(cs) = allowed.as_ref().filter(|cs| !cs.is_empty()) {
                let len = self.rng.range(min as i128, max.max(min) as i128) as usize;
                (0..len)
                    .map(|_| cs[self.rng.below(cs.len() as u64) as usize])
                    .collect()
            } else {
                let len = self.rng.range(min as i128, max.max(min) as i128) as usize;
                let alpha: &[u8] = match self.rng.below(4) {
                    0 => b"0123456789",
                    1 => b"ABCDEFGHIJKLMNOPQRSTUVWXYZ",
                    2 => b"abcdefghijklmnopqrstuvwxyz",
                    _ => b"abcXYZ019 -_.",
                };
                (0..len)
                    .map(|_| alpha[self.rng.below(alpha.len() as u64) as usize] as char)
                    .collect()
            };
            if pattern.is_none_or(|p| pattern_matches(p, &s).unwrap_or(false))
                && charset.is_none_or(|c| charset_matches(c, &s).unwrap_or(false))
            {
                return s;
            }
        }
        String::new()
    }

    pub fn value(&mut self, ty: &Ty, depth: u32) -> Value {
        match ty {
            Ty::Bool => Value::Bool(self.rng.chance(50)),
            Ty::Int { min, max } => Value::Int(self.int_in(
                min.map(|x| x as i128).unwrap_or(I64_MIN),
                max.map(|x| x as i128).unwrap_or(I64_MAX),
                0,
            )),
            t @ Ty::Decimal {
                scale,
                max_fraction_digits,
                ..
            } => {
                let (lo, hi) = t.decimal_unit_bounds().unwrap_or((I64_MIN, I64_MAX));
                let mut u = self.int_in(lo, hi, *scale);
                if let Some(fd) = max_fraction_digits
                    && fd < scale
                {
                    let q = pow10(scale - fd).unwrap_or(1);
                    u = u.div_euclid(q) * q;
                }
                Value::Dec {
                    units: u,
                    scale: *scale,
                }
            }
            Ty::Enum { values } => {
                Value::Str(values[self.rng.below(values.len() as u64) as usize].clone())
            }
            Ty::String {
                min_len,
                max_len,
                pattern,
                charset,
                ..
            } => Value::Str(self.string(*min_len, *max_len, pattern.as_ref(), charset.as_ref())),
            Ty::Identifier {
                max_len, pattern, ..
            } => Value::Str(self.string(1, *max_len, pattern.as_ref(), None)),
            Ty::Date => Value::Str(date_for(self.rng.below(40_000) as u128)),
            Ty::Timestamp { precision, offset } if precision.is_some() || !offset.is_required() => {
                let n = self.rng.below(3_000_000_000) as u128;
                let lens = ts_lengths(*precision);
                Value::Str(ts_with_len(
                    n,
                    lens[self.rng.below(lens.len() as u64) as usize],
                ))
            }
            Ty::Timestamp { .. } => {
                // Canonical UTC form half of the time, otherwise a padded form (fraction
                // and/or offset) of up to 35 characters.
                let n = self.rng.below(3_000_000_000) as u128;
                let len = if self.rng.below(2) == 0 {
                    20
                } else {
                    22 + self.rng.below(14) as usize
                };
                Value::Str(ts_with_len(n, len))
            }
            Ty::Record { fields, .. } => {
                let mut m = BTreeMap::new();
                for f in fields {
                    if matches!(f.ty, Ty::Opaque { .. }) {
                        continue;
                    }
                    if !f.required && self.rng.chance(15) {
                        continue;
                    }
                    if f.nullable && self.rng.chance(15) {
                        m.insert(f.name.clone(), Value::Null);
                        continue;
                    }
                    m.insert(f.name.clone(), self.value(&f.ty, depth + 1));
                }
                Value::Rec(m)
            }
            Ty::Vector {
                item,
                min_len,
                max_len,
                ..
            } => {
                let mut lo = *min_len;
                let mut hi = max_len.unwrap_or(min_len + 4).min(min_len + 6);
                if let Some(b) = self.beyond
                    && max_len.is_none_or(|m| m > b)
                    && self.rng.chance(60)
                {
                    lo = lo.max(b + 1);
                    hi = max_len.unwrap_or(b + 4).min(b + 4).max(lo);
                }
                let n = self.rng.range(lo as i128, hi as i128) as usize;
                Value::List((0..n).map(|_| self.value(item, depth + 1)).collect())
            }
            Ty::Nullable { of } => {
                if self.rng.chance(15) {
                    Value::Null
                } else {
                    self.value(of, depth)
                }
            }
            Ty::TaggedUnion {
                discriminator,
                cases,
            } if !cases.is_empty() => {
                let c = &cases[self.rng.below(cases.len() as u64) as usize];
                let mut v = self.value(&c.ty, depth);
                if let Value::Rec(m) = &mut v {
                    m.insert(discriminator.clone(), Value::Str(c.tag.clone()));
                }
                v
            }
            _ => Value::Null,
        }
    }

    /// A legal input of `ty`, or None if none was found within the attempt budget.
    pub fn sample(&mut self, ty: &Ty) -> Option<Value> {
        for _ in 0..50 {
            let v = self.value(ty, 0);
            if check_value(&v, ty, "").is_ok() {
                return Some(v);
            }
        }
        None
    }
}
