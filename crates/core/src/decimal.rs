//! Exact scaled-integer decimal arithmetic. No binary floating point anywhere.
//!
//! A decimal value is `units * 10^-scale` with `units: i128`. Runtime values must fit
//! the i64 range (`I64_MIN..=I64_MAX`); every arithmetic step is checked against it
//! and reports `E_OVERFLOW` otherwise. The SMT encoding uses the very same bound.
use serde::{Deserialize, Serialize};

pub const I64_MIN: i128 = i64::MIN as i128;
pub const I64_MAX: i128 = i64::MAX as i128;
/// Maximum supported scale/precision (10^18 still fits i64).
pub const MAX_SCALE: u32 = 18;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Rounding {
    /// Fail with `E_INEXACT` when the result is not exactly representable.
    Exact,
    HalfEven,
    /// Ties away from zero.
    HalfUp,
    /// Ties toward zero.
    HalfDown,
    /// Toward zero (truncate).
    Down,
    /// Away from zero.
    Up,
    Floor,
    Ceiling,
}

pub fn pow10(n: u32) -> Option<i128> {
    if n > 36 {
        return None;
    }
    let mut v: i128 = 1;
    for _ in 0..n {
        v = v.checked_mul(10)?;
    }
    Some(v)
}

pub fn in_i64(v: i128) -> bool {
    (I64_MIN..=I64_MAX).contains(&v)
}

/// Parse an exact decimal literal (`-12.340`, `1e3`, `0.5E-2`). Returns `(units, scale)`
/// where scale is the number of fractional digits as written (after exponent shifting).
pub fn parse_decimal(s: &str) -> Result<(i128, u32), String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 80 {
        return Err("invalid decimal".into());
    }
    let (neg, rest) = match s.as_bytes()[0] {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let (mant, exp) = match rest.find(['e', 'E']) {
        Some(i) => (
            &rest[..i],
            rest[i + 1..]
                .parse::<i32>()
                .map_err(|_| "invalid exponent".to_string())?,
        ),
        None => (rest, 0),
    };
    let (ip, fp) = match mant.find('.') {
        Some(i) => (&mant[..i], &mant[i + 1..]),
        None => (mant, ""),
    };
    if ip.is_empty() && fp.is_empty() {
        return Err("invalid decimal".into());
    }
    if !ip.bytes().all(|b| b.is_ascii_digit()) || !fp.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid decimal literal '{s}'"));
    }
    let digits = format!("{ip}{fp}");
    let digits = digits.trim_start_matches('0');
    if digits.len() > 36 {
        return Err("decimal has too many digits".into());
    }
    let mut units: i128 = if digits.is_empty() {
        0
    } else {
        digits.parse::<i128>().map_err(|e| e.to_string())?
    };
    let mut scale: i64 = fp.len() as i64 - exp as i64;
    if scale < 0 {
        units = units
            .checked_mul(pow10((-scale) as u32).ok_or("exponent too large")?)
            .ok_or("decimal overflow")?;
        scale = 0;
    }
    if scale > 36 {
        return Err("decimal scale too large".into());
    }
    if neg {
        units = -units;
    }
    Ok((units, scale as u32))
}

/// Re-express `units` at scale `from` with scale `to` without loss. `None` if inexact or overflow.
pub fn rescale_exact(units: i128, from: u32, to: u32) -> Option<i128> {
    if to >= from {
        units.checked_mul(pow10(to - from)?)
    } else {
        let d = pow10(from - to)?;
        if units % d == 0 {
            Some(units / d)
        } else {
            None
        }
    }
}

/// Integer division `n / d` (d > 0) rounded with `mode`. `None` for `Exact` when inexact.
/// Mirrors the SMT encoding in `contractlens-verify::smt` exactly.
pub fn div_round(n: i128, d: i128, mode: Rounding) -> Option<i128> {
    assert!(d > 0, "divisor must be positive");
    let q = n.div_euclid(d); // floor for d > 0
    let r = n.rem_euclid(d); // 0 <= r < d
    let inexact = r != 0;
    let up1 = q + 1;
    let twice = 2 * r;
    Some(match mode {
        Rounding::Exact => {
            if inexact {
                return None;
            }
            q
        }
        Rounding::Floor => q,
        Rounding::Ceiling => {
            if inexact {
                up1
            } else {
                q
            }
        }
        Rounding::Down => {
            if n >= 0 {
                q
            } else if inexact {
                up1
            } else {
                q
            }
        }
        Rounding::Up => {
            if n >= 0 {
                if inexact { up1 } else { q }
            } else {
                q
            }
        }
        Rounding::HalfUp => {
            if twice > d {
                up1
            } else if twice < d {
                q
            } else if n >= 0 {
                up1
            } else {
                q
            }
        }
        Rounding::HalfDown => {
            if twice > d {
                up1
            } else if twice < d {
                q
            } else if n >= 0 {
                q
            } else {
                up1
            }
        }
        Rounding::HalfEven => {
            if twice > d {
                up1
            } else if twice < d {
                q
            } else if q.rem_euclid(2) == 0 {
                q
            } else {
                up1
            }
        }
    })
}

/// Rescale with rounding.
pub fn rescale_round(units: i128, from: u32, to: u32, mode: Rounding) -> Option<i128> {
    if to >= from {
        units.checked_mul(pow10(to - from)?)
    } else {
        div_round(units, pow10(from - to)?, mode)
    }
}

/// Format `units` at `scale` as canonical decimal text (always `scale` fraction digits).
pub fn fmt_decimal(units: i128, scale: u32) -> String {
    let neg = units < 0;
    let a = units.unsigned_abs().to_string();
    let s = scale as usize;
    let body = if s == 0 {
        a
    } else if a.len() > s {
        format!("{}.{}", &a[..a.len() - s], &a[a.len() - s..])
    } else {
        format!("0.{}{}", "0".repeat(s - a.len()), a)
    };
    if neg { format!("-{body}") } else { body }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_and_format() {
        assert_eq!(parse_decimal("1.005").unwrap(), (1005, 3));
        assert_eq!(parse_decimal("-0.50").unwrap(), (-50, 2));
        assert_eq!(parse_decimal("12").unwrap(), (12, 0));
        assert_eq!(parse_decimal("1e3").unwrap(), (1000, 0));
        assert_eq!(parse_decimal("1.5e-2").unwrap(), (15, 3));
        assert!(parse_decimal("1.2.3").is_err());
        assert!(parse_decimal("NaN").is_err());
        assert_eq!(fmt_decimal(-5, 2), "-0.05");
        assert_eq!(fmt_decimal(12345, 2), "123.45");
        assert_eq!(fmt_decimal(7, 0), "7");
    }
    #[test]
    fn rounding_modes() {
        use Rounding::*;
        let cases: &[(i128, i128, Rounding, Option<i128>)] = &[
            (5, 2, HalfEven, Some(2)),
            (7, 2, HalfEven, Some(4)),
            (-5, 2, HalfEven, Some(-2)),
            (5, 2, HalfUp, Some(3)),
            (-5, 2, HalfUp, Some(-3)),
            (5, 2, HalfDown, Some(2)),
            (-5, 2, HalfDown, Some(-2)),
            (7, 3, Down, Some(2)),
            (-7, 3, Down, Some(-2)),
            (7, 3, Up, Some(3)),
            (-7, 3, Up, Some(-3)),
            (-7, 3, Floor, Some(-3)),
            (-7, 3, Ceiling, Some(-2)),
            (7, 3, Exact, None),
            (6, 3, Exact, Some(2)),
            (1005, 10, HalfEven, Some(100)),
            (1015, 10, HalfEven, Some(102)),
        ];
        for (n, d, m, want) in cases {
            assert_eq!(div_round(*n, *d, *m), *want, "{n}/{d} {m:?}");
        }
    }
    #[test]
    fn rescale() {
        assert_eq!(rescale_exact(1005, 3, 2), None);
        assert_eq!(rescale_exact(1000, 3, 2), Some(100));
        assert_eq!(rescale_exact(12, 2, 4), Some(1200));
    }
}
