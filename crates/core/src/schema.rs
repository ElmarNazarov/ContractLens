//! Canonical schema IR (CL-FR-07). Every importer produces this shape.
use crate::decimal::{parse_decimal, pow10, rescale_exact};
use crate::diag::Diagnostic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(v: &u32) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ty {
    Bool,
    Int {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
    },
    /// Exact decimal represented as scaled integer `units * 10^-scale`.
    Decimal {
        precision: u32,
        scale: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<String>,
        /// Domain narrowing: at most this many fraction digits are significant.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "maxFractionDigits"
        )]
        max_fraction_digits: Option<u32>,
    },
    Enum {
        values: Vec<String>,
    },
    String {
        #[serde(default, skip_serializing_if = "is_zero", rename = "minLen")]
        min_len: u32,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "maxLen")]
        max_len: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        /// Alphabet of the string: one character class of the certified regex subset
        /// ([`crate::regex_subset`]), e.g. `[A-Z0-9]`. Every character must belong to it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        charset: Option<String>,
    },
    /// External identifier; compared as exact strings (leading zeros significant).
    Identifier {
        #[serde(default)]
        namespace: String,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "maxLen")]
        max_len: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
    },
    /// RFC 3339 timestamp with an explicit profile (spec 7.1 "Timestamp(profile explicit)"):
    /// at most `precision` fraction-of-second digits (any of 0..=9 when absent) and an offset
    /// policy. The default profile (`{"kind":"timestamp"}`) is RFC 3339 with any offset.
    Timestamp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        precision: Option<u32>,
        #[serde(default, skip_serializing_if = "TsOffset::is_required")]
        offset: TsOffset,
    },
    /// ISO calendar date YYYY-MM-DD.
    Date,
    Record {
        fields: Vec<Field>,
        #[serde(default, skip_serializing_if = "is_false")]
        closed: bool,
    },
    Vector {
        item: Box<Ty>,
        #[serde(default, skip_serializing_if = "is_zero", rename = "minLen")]
        min_len: u32,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "maxLen")]
        max_len: Option<u32>,
        #[serde(default, skip_serializing_if = "is_false")]
        unique: bool,
    },
    /// `Nullable<T>` (spec 7.1): `null` or a value of `of`. Used for vector items, which have
    /// no field flags; record fields keep their `nullable` flag (D-001-11).
    Nullable {
        of: Box<Ty>,
    },
    /// `TaggedUnion(discriminator, cases)` (spec 7.1): an object whose `discriminator` property
    /// is a string naming one case; the other properties are those of that case's record. The
    /// set of cases is closed: any other tag is outside the domain (D-001-11).
    TaggedUnion {
        discriminator: String,
        cases: Vec<UnionCase>,
    },
    /// Type of the `null` literal (internal).
    Null,
    Ref {
        name: String,
    },
    /// Construct that the importer could not represent. Never silently dropped.
    Opaque {
        reason: String,
    },
}

/// Importer warning: an object schema does not say that it is one, so it accepts other values too.
pub const TYPE_ASSUMED: &str = "SCHEMA_TYPE_ASSUMED";
/// Importer warning: a schema accepts null in place of a whole record.
pub const RECORD_NULLABLE: &str = "SCHEMA_RECORD_NULLABLE";
/// `Nullable<T>` as a field type would give a field two ways to allow null.
pub const NULLABLE_FIELD: &str = "a record field uses its 'nullable' flag, not a nullable type";

/// Offset policy of a timestamp profile.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TsOffset {
    /// Any RFC 3339 offset (`Z` or `+hh:mm`/`-hh:mm`) must be present.
    #[default]
    Required,
    /// The timestamp must be in UTC: offset `Z` (either case) or `+00:00`.
    Utc,
}

impl TsOffset {
    pub fn is_required(&self) -> bool {
        *self == TsOffset::Required
    }
}

/// One case of a [`Ty::TaggedUnion`]: the tag value and the record of the other properties.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct UnionCase {
    pub tag: String,
    #[serde(rename = "type")]
    pub ty: Ty,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Annotations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub identity: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pii: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    /// Approved equality relation name (e.g. "exact", "case-insensitive" — only "exact" is certified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency_field: Option<String>,
}

impl Annotations {
    pub fn is_empty(&self) -> bool {
        *self == Annotations::default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct SourceLoc {
    pub pointer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Ty,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Annotations::is_empty")]
    pub annotations: Annotations,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLoc>,
    /// Declared deprecated by the source schema (JSON Schema/OpenAPI `deprecated`, GraphQL
    /// `@deprecated`, OData `Core.Revisions`). Informational: it never changes the domain, but
    /// schema drift reports a change of it (CL-FR-26).
    #[serde(default, skip_serializing_if = "is_false")]
    pub deprecated: bool,
}

impl Field {
    pub fn new(name: &str, ty: Ty, required: bool, nullable: bool) -> Self {
        Field {
            name: name.into(),
            ty,
            required,
            nullable,
            default: None,
            annotations: Annotations::default(),
            source: None,
            deprecated: false,
        }
    }
}

/// A source constraint the importer did not model. Retained with its location so that
/// it is never silently removed (CL-FR-03, §11 "Schema unsupported but ignored").
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct OpaqueConstraint {
    pub path: String,
    pub keyword: String,
    pub value: serde_json::Value,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SchemaIr {
    pub kind: String,
    pub name: String,
    pub format: String,
    #[serde(default)]
    pub format_version: String,
    pub source_digest: String,
    pub entities: BTreeMap<String, Ty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default)]
    pub unsupported: Vec<OpaqueConstraint>,
    #[serde(default)]
    pub diagnostics: Vec<Diagnostic>,
    /// Enum values declared deprecated, by enum entity name (GraphQL `@deprecated` on a value,
    /// OData `Core.Revisions` on a member). Informational, like [`Field::deprecated`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deprecated_values: BTreeMap<String, Vec<String>>,
}

impl SchemaIr {
    pub fn new(name: &str, format: &str, format_version: &str, source_digest: String) -> Self {
        SchemaIr {
            kind: crate::SCHEMA_IR_VERSION.into(),
            name: name.into(),
            format: format.into(),
            format_version: format_version.into(),
            source_digest,
            entities: BTreeMap::new(),
            root: None,
            unsupported: vec![],
            diagnostics: vec![],
            deprecated_values: BTreeMap::new(),
        }
    }
    pub fn digest(&self) -> String {
        crate::digest::digest_json(self)
    }

    /// Resolve an entity (or the root when `name` is None) into a fully expanded type.
    /// Recursive references are not unrolled: they become `Opaque` with a diagnostic.
    /// Expansion is bounded by [`MAX_EXPANDED_NODES`] (CL-NFR-02): a reference graph that
    /// would inline into more type nodes (e.g. a DAG of definitions that reference each
    /// other twice) is cut off with `Opaque` instead of growing exponentially.
    pub fn resolve_entity(&self, name: Option<&str>) -> Result<Ty, String> {
        let mut total = MAX_EXPANDED_NODES;
        self.resolve_entity_budgeted(name, &mut total)
    }

    /// [`Self::resolve_entity`] drawing on a node budget shared by several resolutions (e.g. every
    /// entity of a document), so that many entities that each stay under
    /// [`MAX_EXPANDED_NODES`] cannot add up to an unbounded amount of work (CL-NFR-02). One
    /// resolution never uses more than [`MAX_EXPANDED_NODES`]; the nodes it used are deducted
    /// from `total`. With `total` exhausted the result is `Opaque` (budget exceeded).
    pub fn resolve_entity_budgeted(
        &self,
        name: Option<&str>,
        total: &mut usize,
    ) -> Result<Ty, String> {
        let n = match name.or(self.root.as_deref()) {
            Some(n) => n.to_string(),
            None if self.entities.len() == 1 => {
                self.entities.keys().next().cloned().unwrap_or_default()
            }
            None => {
                return Err(format!(
                    "schema '{}' has several entities; specify one of: {}",
                    self.name,
                    self.entities.keys().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        };
        let t = self
            .entities
            .get(&n)
            .ok_or_else(|| format!("entity '{n}' not found in schema '{}'", self.name))?;
        let mut stack = vec![n.clone()];
        let start = MAX_EXPANDED_NODES.min(*total);
        let mut budget = start;
        let r = self.expand(t, &mut stack, 0, &mut budget);
        *total -= start - budget;
        Ok(r)
    }

    fn expand(&self, t: &Ty, stack: &mut Vec<String>, depth: usize, budget: &mut usize) -> Ty {
        if *budget == 0 {
            return Ty::Opaque {
                reason: format!(
                    "type expansion node budget ({MAX_EXPANDED_NODES}) exceeded; reference graph too large to inline"
                ),
            };
        }
        *budget -= 1;
        if depth > 32 {
            return Ty::Opaque {
                reason: "reference depth limit (32) exceeded".into(),
            };
        }
        match t {
            Ty::Ref { name } => {
                if stack.contains(name) {
                    return Ty::Opaque {
                        reason: format!(
                            "recursive reference to '{name}' (no declared finite unroll)"
                        ),
                    };
                }
                match self.entities.get(name) {
                    Some(inner) => {
                        stack.push(name.clone());
                        let r = self.expand(inner, stack, depth + 1, budget);
                        stack.pop();
                        r
                    }
                    None => Ty::Opaque {
                        reason: format!("unresolved reference '{name}'"),
                    },
                }
            }
            Ty::Record { fields, closed } => Ty::Record {
                fields: fields
                    .iter()
                    .map(|f| Field {
                        ty: self.expand(&f.ty, stack, depth + 1, budget),
                        ..f.clone()
                    })
                    .collect(),
                closed: *closed,
            },
            Ty::Vector {
                item,
                min_len,
                max_len,
                unique,
            } => Ty::Vector {
                item: Box::new(self.expand(item, stack, depth + 1, budget)),
                min_len: *min_len,
                max_len: *max_len,
                unique: *unique,
            },
            Ty::Nullable { of } => Ty::Nullable {
                of: Box::new(self.expand(of, stack, depth + 1, budget)),
            },
            Ty::TaggedUnion {
                discriminator,
                cases,
            } => Ty::TaggedUnion {
                discriminator: discriminator.clone(),
                cases: cases
                    .iter()
                    .map(|c| UnionCase {
                        tag: c.tag.clone(),
                        ty: self.expand(&c.ty, stack, depth + 1, budget),
                    })
                    .collect(),
            },
            other => other.clone(),
        }
    }
}

/// Upper bound on the number of type nodes produced when inlining `$ref`s for one entity.
pub const MAX_EXPANDED_NODES: usize = 10_000;

thread_local! {
    static RE_CACHE: std::cell::RefCell<BTreeMap<String, Option<regex::Regex>>> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

fn cached_match(
    key: String,
    rust: impl FnOnce() -> Result<String, String>,
    s: &str,
) -> Result<bool, String> {
    RE_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let re = c.entry(key.clone()).or_insert_with(|| {
            rust().ok().and_then(|r| {
                regex::RegexBuilder::new(&r)
                    .size_limit(1 << 20)
                    .build()
                    .ok()
            })
        });
        match re {
            Some(r) => Ok(r.is_match(s)),
            None => Err(format!("unsupported {key}")),
        }
    })
}

/// Whole-string match of an IR pattern in the certified regex subset
/// ([`crate::regex_subset`]: ECMA-262 syntax and meaning, ASCII `\d \w \b`; linear time).
/// A pattern outside the subset is an error, never approximated.
pub fn pattern_matches(pat: &str, s: &str) -> Result<bool, String> {
    cached_match(
        format!("pattern '{pat}'"),
        || crate::regex_subset::to_rust(pat),
        s,
    )
}

/// Why an IR pattern cannot be enforced: outside the certified subset, or too large to compile.
fn pattern_error(pat: &str) -> Result<(), String> {
    crate::regex_subset::to_rust(pat).map_err(|e| format!("pattern '{pat}': {e}"))?;
    pattern_matches(pat, "").map(|_| ())
}

/// Whether every character of `s` belongs to the charset (one class of the certified subset).
pub fn charset_matches(cs: &str, s: &str) -> Result<bool, String> {
    cached_match(
        format!("charset '{cs}'"),
        || crate::regex_subset::charset_to_rust(cs),
        s,
    )
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn digits(s: &str) -> Option<u32> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

pub fn parse_date(s: &str) -> Option<(i64, u32, u32)> {
    // Byte-indexed slicing below is only valid on ASCII text (untrusted input).
    if !s.is_ascii() || s.len() != 10 || &s[4..5] != "-" || &s[7..8] != "-" {
        return None;
    }
    let y = digits(&s[0..4])? as i64;
    let m = digits(&s[5..7])?;
    let d = digits(&s[8..10])?;
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some((y, m, d))
}

/// Parse RFC 3339 `YYYY-MM-DDTHH:MM:SS[.f]Z|±HH:MM`. Returns (date, seconds-of-day, offset-seconds).
pub fn parse_timestamp(s: &str) -> Option<((i64, u32, u32), i64, i64)> {
    parse_timestamp_profile(s).map(|(d, secs, off, _, _)| (d, secs, off))
}

/// Number of fraction-of-second digits and whether the offset is UTC (`Z`, `z` or `+00:00`) of
/// an RFC 3339 timestamp.
pub fn timestamp_profile_of(s: &str) -> Option<(u32, bool)> {
    parse_timestamp_profile(s).map(|(_, _, _, f, utc)| (f, utc))
}

fn parse_timestamp_profile(s: &str) -> Option<((i64, u32, u32), i64, i64, u32, bool)> {
    if !s.is_ascii() || s.len() < 20 {
        return None;
    }
    let date = parse_date(&s[..10])?;
    let rest = &s[10..];
    if !(rest.starts_with('T') || rest.starts_with('t')) {
        return None;
    }
    let t = &rest[1..];
    if t.len() < 9 || &t[2..3] != ":" || &t[5..6] != ":" {
        return None;
    }
    let hh = digits(&t[0..2])?;
    let mm = digits(&t[3..5])?;
    let ss = digits(&t[6..8])?;
    if hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut tail = &t[8..];
    let mut frac = 0;
    if let Some(f) = tail.strip_prefix('.') {
        let n = f.bytes().take_while(|b| b.is_ascii_digit()).count();
        if n == 0 || n > 9 {
            return None;
        }
        frac = n as u32;
        tail = &f[n..];
    }
    let utc = matches!(tail, "Z" | "z" | "+00:00");
    let off = if tail == "Z" || tail == "z" {
        0
    } else {
        if tail.len() != 6 || &tail[3..4] != ":" {
            return None;
        }
        let sign = match &tail[0..1] {
            "+" => 1,
            "-" => -1,
            _ => return None,
        };
        let oh = digits(&tail[1..3])? as i64;
        let om = digits(&tail[4..6])? as i64;
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * 3600 + om * 60)
    };
    Some((date, (hh * 3600 + mm * 60 + ss) as i64, off, frac, utc))
}

impl Ty {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Ty::Bool => "bool",
            Ty::Int { .. } => "int",
            Ty::Decimal { .. } => "decimal",
            Ty::Enum { .. } => "enum",
            Ty::String { .. } => "string",
            Ty::Identifier { .. } => "identifier",
            Ty::Timestamp { .. } => "timestamp",
            Ty::Date => "date",
            Ty::Record { .. } => "record",
            Ty::Vector { .. } => "vector",
            Ty::Nullable { .. } => "nullable",
            Ty::TaggedUnion { .. } => "tagged_union",
            Ty::Null => "null",
            Ty::Ref { .. } => "ref",
            Ty::Opaque { .. } => "opaque",
        }
    }
    pub fn string() -> Ty {
        Ty::String {
            min_len: 0,
            max_len: None,
            pattern: None,
            format: None,
            charset: None,
        }
    }
    /// Timestamp with the default profile (any RFC 3339 offset, 0..=9 fraction digits).
    pub fn timestamp() -> Ty {
        Ty::Timestamp {
            precision: None,
            offset: TsOffset::Required,
        }
    }
    /// Whether every timestamp of profile `self` also satisfies profile `other` (both must be
    /// timestamps). Used for static assignability and chain hand-offs: the encoder does not
    /// model timestamp contents, so a narrower target profile is never "proved" by it.
    pub fn timestamp_within(&self, other: &Ty) -> bool {
        match (self, other) {
            (
                Ty::Timestamp {
                    precision: p1,
                    offset: o1,
                },
                Ty::Timestamp {
                    precision: p2,
                    offset: o2,
                },
            ) => {
                let digits_ok = p1.unwrap_or(9) <= p2.unwrap_or(9);
                let offset_ok = o2.is_required() || *o1 == TsOffset::Utc;
                digits_ok && offset_ok
            }
            _ => false,
        }
    }
    /// The record type of a union case, with the discriminator added as a required one-value
    /// enum (the view `match_tag` gives a case body).
    pub fn union_case_record(discriminator: &str, case: &UnionCase) -> Option<Ty> {
        let Ty::Record { fields, closed } = &case.ty else {
            return None;
        };
        let mut fs = vec![Field::new(
            discriminator,
            Ty::Enum {
                values: vec![case.tag.clone()],
            },
            true,
            false,
        )];
        fs.extend(fields.iter().cloned());
        Some(Ty::Record {
            fields: fs,
            closed: *closed,
        })
    }
    pub fn int() -> Ty {
        Ty::Int {
            min: None,
            max: None,
        }
    }
    pub fn is_stringy(&self) -> bool {
        matches!(
            self,
            Ty::String { .. }
                | Ty::Identifier { .. }
                | Ty::Timestamp { .. }
                | Ty::Date
                | Ty::Enum { .. }
        )
    }
    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Int { .. } | Ty::Decimal { .. })
    }
    /// Scale of a numeric type (0 for ints).
    pub fn scale(&self) -> Option<u32> {
        match self {
            Ty::Int { .. } => Some(0),
            Ty::Decimal { scale, .. } => Some(*scale),
            _ => None,
        }
    }

    /// Inclusive bounds of a decimal type in units of its own scale.
    pub fn decimal_unit_bounds(&self) -> Option<(i128, i128)> {
        let Ty::Decimal {
            precision,
            scale,
            min,
            max,
            ..
        } = self
        else {
            return None;
        };
        let p = pow10((*precision).min(18)).unwrap_or(i64::MAX as i128);
        let mut lo = -(p - 1);
        let mut hi = p - 1;
        lo = lo.max(crate::decimal::I64_MIN);
        hi = hi.min(crate::decimal::I64_MAX);
        // A bound too large for exact arithmetic at this scale lies beyond every value of the
        // type: on the excluding side it leaves an empty range, it is never ignored.
        if let Some(m) = min
            && let Ok((u, s)) = parse_decimal(m)
            && let Some(v) = ceil_rescale(u, s, *scale).or((u > 0).then_some(p))
        {
            lo = lo.max(v);
        }
        if let Some(m) = max
            && let Ok((u, s)) = parse_decimal(m)
            && let Some(v) = floor_rescale(u, s, *scale).or((u < 0).then_some(-p))
        {
            hi = hi.min(v);
        }
        Some((lo, hi))
    }

    pub fn check_decimal_units(&self, units: i128) -> Result<(), String> {
        let Ty::Decimal {
            scale,
            max_fraction_digits,
            ..
        } = self
        else {
            return Ok(());
        };
        let (lo, hi) = self.decimal_unit_bounds().unwrap_or((i128::MIN, i128::MAX));
        if units < lo || units > hi {
            return Err(format!(
                "{} outside allowed range",
                crate::decimal::fmt_decimal(units, *scale)
            ));
        }
        if let Some(fd) = max_fraction_digits
            && *fd < *scale
        {
            let step = pow10(scale - fd).unwrap_or(1);
            if units % step != 0 {
                return Err(format!(
                    "{} has more than {fd} significant fraction digits",
                    crate::decimal::fmt_decimal(units, *scale)
                ));
            }
        }
        Ok(())
    }

    pub fn check_string(&self, s: &str) -> Result<(), String> {
        let n = s.chars().count() as u64;
        match self {
            Ty::String {
                min_len,
                max_len,
                pattern,
                format,
                charset,
            } => {
                if n < *min_len as u64 {
                    return Err(format!("string shorter than {min_len}"));
                }
                if let Some(m) = max_len
                    && n > *m as u64
                {
                    return Err(format!("string longer than {m}"));
                }
                if let Some(c) = charset
                    && !charset_matches(c, s)?
                {
                    return Err(format!("string has characters outside charset {c}"));
                }
                if let Some(p) = pattern
                    && !pattern_matches(p, s)?
                {
                    return Err(format!("string does not match pattern {p}"));
                }
                match format.as_deref() {
                    Some("date-time") if parse_timestamp(s).is_none() => {
                        return Err("not an RFC 3339 date-time".into());
                    }
                    Some("date") if parse_date(s).is_none() => return Err("not an ISO date".into()),
                    _ => {}
                }
                Ok(())
            }
            Ty::Identifier {
                max_len, pattern, ..
            } => {
                if n == 0 {
                    return Err("identifier must not be empty".into());
                }
                if let Some(m) = max_len
                    && n > *m as u64
                {
                    return Err(format!("identifier longer than {m}"));
                }
                if let Some(p) = pattern
                    && !pattern_matches(p, s)?
                {
                    return Err(format!("identifier does not match pattern {p}"));
                }
                Ok(())
            }
            Ty::Timestamp { precision, offset } => {
                let (frac, utc) = timestamp_profile_of(s)
                    .ok_or_else(|| "not an RFC 3339 timestamp with offset".to_string())?;
                if let Some(p) = precision
                    && frac > *p
                {
                    return Err(format!(
                        "timestamp has {frac} fraction-of-second digits; the profile allows at most {p}"
                    ));
                }
                if *offset == TsOffset::Utc && !utc {
                    return Err("timestamp is not in UTC (offset Z or +00:00 required)".into());
                }
                Ok(())
            }
            Ty::Date => parse_date(s)
                .map(|_| ())
                .ok_or_else(|| "not an ISO date".into()),
            Ty::Enum { values } => {
                if values.iter().any(|v| v == s) {
                    Ok(())
                } else {
                    Err(format!("'{s}' not in enum"))
                }
            }
            _ => Ok(()),
        }
    }

    /// Look up a nested field type by path. An empty path names no field (`None`).
    pub fn field_at(&self, path: &[String]) -> Option<&Field> {
        let Ty::Record { fields, .. } = self else {
            return None;
        };
        let first = path.first()?;
        let f = fields.iter().find(|f| &f.name == first)?;
        if path.len() == 1 {
            Some(f)
        } else {
            f.ty.field_at(&path[1..])
        }
    }

    pub fn field_at_mut(&mut self, path: &[String]) -> Option<&mut Field> {
        let Ty::Record { fields, .. } = self else {
            return None;
        };
        let first = path.first()?;
        let f = fields.iter_mut().find(|f| &f.name == first)?;
        if path.len() == 1 {
            Some(f)
        } else {
            f.ty.field_at_mut(&path[1..])
        }
    }

    /// All leaf paths (records flattened; vectors are leaves).
    pub fn leaf_paths(&self) -> Vec<Vec<String>> {
        let mut out = vec![];
        fn go(t: &Ty, pre: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
            if let Ty::Record { fields, .. } = t {
                for f in fields {
                    pre.push(f.name.clone());
                    go(&f.ty, pre, out);
                    pre.pop();
                }
            } else {
                out.push(pre.clone());
            }
        }
        go(self, &mut vec![], &mut out);
        out
    }

    /// Collect `Opaque` types reachable from this type with their paths.
    pub fn opaque_parts(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        fn go(t: &Ty, p: &str, out: &mut Vec<(String, String)>) {
            match t {
                Ty::Opaque { reason } => out.push((p.to_string(), reason.clone())),
                Ty::Record { fields, .. } => {
                    for f in fields {
                        go(
                            &f.ty,
                            &if p.is_empty() {
                                f.name.clone()
                            } else {
                                format!("{p}.{}", f.name)
                            },
                            out,
                        )
                    }
                }
                Ty::Vector { item, .. } => go(item, &format!("{p}[]"), out),
                Ty::Nullable { of } => go(of, p, out),
                Ty::TaggedUnion { cases, .. } => {
                    for c in cases {
                        go(&c.ty, &format!("{p}<{}>", c.tag), out)
                    }
                }
                _ => {}
            }
        }
        go(self, "", &mut out);
        out
    }

    /// Structural errors of a type, as (path, message): tagged unions with an empty or
    /// redeclared discriminator, duplicate or empty tags, non-record cases; nested or null
    /// `Nullable`; timestamp precision above 9; string length bounds out of order; patterns and
    /// charsets outside the certified regex subset. A type with such errors is refused
    /// (`SCHEMA_TYPE_INVALID`) instead of being given a meaning the runtime cannot honour.
    pub fn structure_errors(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        fn sub(p: &str, k: &str) -> String {
            if p.is_empty() {
                k.to_string()
            } else {
                format!("{p}.{k}")
            }
        }
        fn go(t: &Ty, p: &str, out: &mut Vec<(String, String)>) {
            let mut bad = |m: String| out.push((p.to_string(), m));
            match t {
                Ty::String {
                    min_len,
                    max_len,
                    pattern,
                    charset,
                    ..
                } => {
                    if max_len.is_some_and(|m| m < *min_len) {
                        bad("string maxLen is below minLen".into());
                    }
                    if let Some(pat) = pattern
                        && let Err(e) = pattern_error(pat)
                    {
                        bad(e);
                    }
                    if let Some(cs) = charset
                        && let Err(e) = crate::regex_subset::charset_to_rust(cs)
                    {
                        bad(e);
                    }
                }
                Ty::Decimal { min, max, .. } => {
                    // An unreadable bound would otherwise be dropped from the domain silently.
                    for (k, b) in [("min", min), ("max", max)] {
                        if let Some(Err(e)) = b.as_deref().map(parse_decimal) {
                            bad(format!("decimal {k} is not an exact bound: {e}"));
                        }
                    }
                }
                Ty::Identifier {
                    pattern: Some(pat), ..
                } => {
                    if let Err(e) = pattern_error(pat) {
                        bad(e);
                    }
                }
                Ty::Timestamp {
                    precision: Some(n), ..
                } if *n > 9 => bad(format!("timestamp precision {n} exceeds 9 fraction digits")),
                Ty::Record { fields, .. } => {
                    for f in fields {
                        if matches!(f.ty, Ty::Nullable { .. }) {
                            out.push((sub(p, &f.name), NULLABLE_FIELD.into()));
                        }
                        go(&f.ty, &sub(p, &f.name), out);
                    }
                }
                Ty::Vector { item, .. } => go(item, &format!("{p}[]"), out),
                Ty::Nullable { of } => {
                    if matches!(**of, Ty::Nullable { .. } | Ty::Null) {
                        bad("Nullable must wrap a non-null value type".into());
                    }
                    go(of, p, out);
                }
                Ty::TaggedUnion {
                    discriminator,
                    cases,
                } => {
                    if discriminator.is_empty() {
                        bad("tagged union has an empty discriminator".into());
                    }
                    if cases.is_empty() {
                        bad("tagged union has no cases".into());
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    for c in cases {
                        let at = format!("{p}<{}>", c.tag);
                        if c.tag.is_empty() || !seen.insert(c.tag.as_str()) {
                            out.push((at.clone(), "empty or duplicate union tag".into()));
                        }
                        match &c.ty {
                            Ty::Record { fields, .. } => {
                                if fields.iter().any(|f| &f.name == discriminator) {
                                    out.push((
                                        at.clone(),
                                        format!("case record redeclares the discriminator '{discriminator}'"),
                                    ));
                                }
                                go(&c.ty, &at, out);
                            }
                            Ty::Ref { .. } | Ty::Opaque { .. } => go(&c.ty, &at, out),
                            other => out.push((
                                at,
                                format!("union case must be a record, not {}", other.kind_name()),
                            )),
                        }
                    }
                }
                _ => {}
            }
        }
        go(self, "", &mut out);
        out
    }
}

fn floor_rescale(u: i128, s: u32, to: u32) -> Option<i128> {
    if to >= s {
        rescale_exact(u, s, to)
    } else {
        Some(u.div_euclid(pow10(s - to)?))
    }
}
fn ceil_rescale(u: i128, s: u32, to: u32) -> Option<i128> {
    if to >= s {
        rescale_exact(u, s, to)
    } else {
        let d = pow10(s - to)?;
        Some(-((-u).div_euclid(d)))
    }
}

/// Reviewed semantic annotations for one schema revision (CL-FR-08). Annotations are
/// never inferred from field names; an unapproved annotation set is not applied to proofs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnnotationSet {
    /// Logical name of the schema the set was reviewed for (the project schema name). A set
    /// that names a schema whose digest has changed is stale and blocks, instead of silently
    /// disappearing.
    pub schema: String,
    pub schema_digest: String,
    #[serde(default)]
    pub revision: u32,
    #[serde(default)]
    pub reviewer: Option<String>,
    #[serde(default)]
    pub approved: bool,
    /// Keys are `Entity.path.to.field`.
    pub fields: BTreeMap<String, Annotations>,
}

/// The only equality relation the proofs and the runtime implement. Any other declared relation
/// (case-insensitive, trimmed, ...) needs a reviewed quotient that does not exist yet.
pub const EXACT_EQUALITY: &str = "exact";

impl AnnotationSet {
    /// Whether this set was written for the schema with the given logical name.
    pub fn names(&self, schema_name: &str) -> bool {
        self.schema == schema_name
    }

    /// Apply approved annotations to a schema. Nothing is applied unless the whole set is
    /// valid: approved, with a reviewer, for this schema revision, with known fields and
    /// supported equality relations. Errors (`ANNOTATIONS_*`, `ANNOTATION_*`) make the
    /// compiler refuse mappings over the schema (`SCHEMA_ANNOTATIONS_INVALID`).
    pub fn apply(&self, schema: &mut SchemaIr) -> Vec<Diagnostic> {
        let mut d = vec![];
        if !self.approved {
            d.push(Diagnostic::warning(
                "ANNOTATIONS_UNAPPROVED",
                "",
                format!(
                    "annotation set for '{}' is not approved; not applied",
                    self.schema
                ),
            ));
            return d;
        }
        if self.reviewer.as_deref().is_none_or(|r| r.trim().is_empty()) {
            d.push(Diagnostic::error(
                "ANNOTATIONS_REVIEWER_REQUIRED",
                "/reviewer",
                format!(
                    "annotation set for '{}' is marked approved but names no reviewer",
                    self.schema
                ),
            ));
            return d;
        }
        if self.schema_digest != schema.source_digest {
            d.push(Diagnostic::error(
                "ANNOTATIONS_STALE",
                "/schemaDigest",
                format!(
                    "annotation set for '{}' was reviewed for schema digest {}, but the schema is now {}; re-review the annotations",
                    self.schema, self.schema_digest, schema.source_digest
                ),
            ));
            return d;
        }
        let esc = |k: &str| k.replace('~', "~0").replace('/', "~1");
        let mut targets = vec![];
        for (k, a) in &self.fields {
            let at = format!("/fields/{}", esc(k));
            if let Some(e) = &a.equality
                && e != EXACT_EQUALITY
            {
                d.push(Diagnostic::error(
                    "ANNOTATION_EQUALITY_UNSUPPORTED",
                    &at,
                    format!("equality relation '{e}' is not supported; only '{EXACT_EQUALITY}' is certified"),
                ));
            }
            let parts: Vec<String> = k.split('.').map(String::from).collect();
            let known = parts.len() > 1
                && schema
                    .entities
                    .get(&parts[0])
                    .and_then(|t| t.field_at(&parts[1..]))
                    .is_some();
            if known {
                targets.push((parts, a));
            } else {
                d.push(Diagnostic::error(
                    "ANNOTATION_UNKNOWN_FIELD",
                    &at,
                    format!("annotated field '{k}' does not exist"),
                ));
            }
        }
        if crate::diag::has_errors(&d) {
            return d;
        }
        for (parts, a) in targets {
            if let Some(f) = schema
                .entities
                .get_mut(&parts[0])
                .and_then(|t| t.field_at_mut(&parts[1..]))
            {
                f.annotations = a.clone();
            }
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multibyte_dates_and_timestamps_are_rejected_without_panic() {
        // 10 bytes, but byte 4 falls inside the two-byte 'é'.
        assert_eq!(parse_date("aaa\u{e9}-1-01"), None);
        assert_eq!(parse_timestamp("2024-01-01T0\u{e9}:00:00Z"), None);
        assert_eq!(parse_timestamp("2024-01-01T00:00:00+0\u{e9}:0"), None);
        assert_eq!(parse_timestamp("2024-01-01T00:00:00.\u{e9}Z"), None);
        assert!(Ty::Date.check_string("aaa\u{e9}-1-01").is_err());
        let s = Ty::String {
            min_len: 0,
            max_len: None,
            pattern: None,
            format: Some("date-time".into()),
            charset: None,
        };
        assert!(s.check_string("2024-01-01T0\u{e9}:00:00Z").is_err());
        assert_eq!(parse_date("2024-02-29"), Some((2024, 2, 29)));
        assert!(parse_timestamp("2024-01-01T00:00:00+01:30").is_some());
    }

    fn count_nodes(t: &Ty) -> usize {
        1 + match t {
            Ty::Record { fields, .. } => fields.iter().map(|f| count_nodes(&f.ty)).sum(),
            Ty::Vector { item, .. } => count_nodes(item),
            _ => 0,
        }
    }

    #[test]
    fn ref_expansion_is_bounded() {
        // d_i = {a: d_{i-1}, b: d_{i-1}}: 2^25 leaves when fully inlined.
        let mut s = SchemaIr::new("bomb", "test", "1", "sha256:bomb".into());
        s.entities.insert("d0".into(), Ty::int());
        for i in 1..=24 {
            let r = Ty::Ref {
                name: format!("d{}", i - 1),
            };
            s.entities.insert(
                format!("d{i}"),
                Ty::Record {
                    fields: vec![
                        Field::new("a", r.clone(), true, false),
                        Field::new("b", r, true, false),
                    ],
                    closed: true,
                },
            );
        }
        s.entities.insert(
            "Root".into(),
            Ty::Record {
                fields: vec![Field::new("x", Ty::Ref { name: "d24".into() }, true, false)],
                closed: true,
            },
        );
        let t = s.resolve_entity(Some("Root")).unwrap();
        assert!(count_nodes(&t) <= 2 * MAX_EXPANDED_NODES);
        let opaque = t.opaque_parts();
        assert!(
            opaque.iter().any(|(_, r)| r.contains("expansion")),
            "{opaque:?}"
        );
        // Small acyclic graphs still expand fully.
        let t = s.resolve_entity(Some("d3")).unwrap();
        assert!(t.opaque_parts().is_empty());
        assert_eq!(count_nodes(&t), 15);
    }
}
