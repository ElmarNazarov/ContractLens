//! Runtime value model. `Missing` (absent key) and `Null` are distinct (CL-FR-07).
use crate::decimal::{fmt_decimal, parse_decimal, rescale_exact};
use crate::interp::RtError;
use crate::schema::Ty;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Value {
    Missing,
    Null,
    Bool(bool),
    Int(i128),
    Dec { units: i128, scale: u32 },
    Str(String),
    List(Vec<Value>),
    Rec(BTreeMap<String, Value>),
}

impl Value {
    pub fn is_absent(&self) -> bool {
        matches!(self, Value::Missing | Value::Null)
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Missing => "missing",
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Dec { .. } => "decimal",
            Value::Str(_) => "string",
            Value::List(_) => "list",
            Value::Rec(_) => "record",
        }
    }
    /// Numeric view as (units, scale).
    pub fn num(&self) -> Option<(i128, u32)> {
        match self {
            Value::Int(v) => Some((*v, 0)),
            Value::Dec { units, scale } => Some((*units, *scale)),
            _ => None,
        }
    }
    /// Value at a dotted path; Missing if any step is absent, Null if a step is null.
    pub fn at_path(&self, path: &[String]) -> Value {
        let mut cur = self;
        for p in path {
            match cur {
                Value::Rec(m) => match m.get(p) {
                    Some(v) => cur = v,
                    None => return Value::Missing,
                },
                Value::Null => return Value::Null,
                _ => return Value::Missing,
            }
        }
        cur.clone()
    }
    /// Set value at path inside records (creating records). Missing removes the key.
    pub fn set_path(&mut self, path: &[String], v: Value) {
        if path.is_empty() {
            *self = v;
            return;
        }
        if !matches!(self, Value::Rec(_)) {
            *self = Value::Rec(BTreeMap::new());
        }
        if let Value::Rec(m) = self {
            if path.len() == 1 {
                if v == Value::Missing {
                    m.remove(&path[0]);
                } else {
                    m.insert(path[0].clone(), v);
                }
            } else {
                let e = m
                    .entry(path[0].clone())
                    .or_insert_with(|| Value::Rec(BTreeMap::new()));
                e.set_path(&path[1..], v);
            }
        }
    }

    /// Untyped JSON rendering (numbers exact, decimals with their scale).
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::Missing | Value::Null => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Int(i) => J::Number(i.to_string().parse().expect("int")),
            Value::Dec { units, scale } => {
                J::Number(fmt_decimal(*units, *scale).parse().expect("dec"))
            }
            Value::Str(s) => J::String(s.clone()),
            Value::List(v) => J::Array(v.iter().map(|x| x.to_json()).collect()),
            Value::Rec(m) => J::Object(
                m.iter()
                    .filter(|(_, v)| **v != Value::Missing)
                    .map(|(k, v)| (k.clone(), v.to_json()))
                    .collect(),
            ),
        }
    }

    /// Human/debug rendering used in witnesses: missing is rendered as `{"$missing":true}` marker.
    pub fn to_witness_json(&self) -> serde_json::Value {
        match self {
            Value::Missing => serde_json::json!({"$missing": true}),
            Value::List(v) => {
                serde_json::Value::Array(v.iter().map(|x| x.to_witness_json()).collect())
            }
            Value::Rec(m) => serde_json::Value::Object(
                m.iter()
                    .map(|(k, v)| (k.clone(), v.to_witness_json()))
                    .collect(),
            ),
            other => other.to_json(),
        }
    }
}

pub fn path_of(s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![];
    }
    s.split('.').map(|x| x.to_string()).collect()
}

/// Canonical JSON: object keys sorted (bytewise), no insignificant whitespace,
/// numbers emitted exactly as parsed (arbitrary precision), strings JSON-escaped.
pub fn canonical_json(v: &serde_json::Value) -> String {
    let mut out = String::new();
    write_canon(v, &mut out);
    out
}

fn write_canon(v: &serde_json::Value, out: &mut String) {
    use serde_json::Value as J;
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Number(n) => out.push_str(&n.to_string()),
        J::String(s) => out.push_str(&serde_json::to_string(s).expect("string")),
        J::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canon(x, out);
            }
            out.push(']');
        }
        J::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).expect("key"));
                out.push(':');
                write_canon(&m[*k], out);
            }
            out.push('}');
        }
    }
}

fn derr(path: &str, msg: impl Into<String>) -> RtError {
    RtError::new("E_DOMAIN", path, msg)
}

/// Convert JSON into a typed runtime value, enforcing the domain described by `ty`
/// (bounds, enum membership, lengths, closed records, presence and nullability).
pub fn from_json_typed(j: &serde_json::Value, ty: &Ty, path: &str) -> Result<Value, RtError> {
    use serde_json::Value as J;
    if let Ty::Nullable { of } = ty {
        return match j {
            J::Null => Ok(Value::Null),
            _ => from_json_typed(j, of, path),
        };
    }
    if let J::Null = j {
        return Err(derr(path, "null not allowed here"));
    }
    match ty {
        Ty::Bool => match j {
            J::Bool(b) => Ok(Value::Bool(*b)),
            _ => Err(derr(path, "expected boolean")),
        },
        Ty::Int { min, max } => {
            let n = match j {
                J::Number(n) => n.to_string(),
                _ => return Err(derr(path, "expected integer")),
            };
            let (u, s) = parse_decimal(&n).map_err(|e| derr(path, e))?;
            let v = rescale_exact(u, s, 0)
                .ok_or_else(|| derr(path, "expected integer, got fraction"))?;
            if !crate::decimal::in_i64(v) {
                return Err(derr(path, "integer outside 64-bit range"));
            }
            if let Some(m) = min
                && v < *m as i128
            {
                return Err(derr(path, format!("{v} < minimum {m}")));
            }
            if let Some(m) = max
                && v > *m as i128
            {
                return Err(derr(path, format!("{v} > maximum {m}")));
            }
            Ok(Value::Int(v))
        }
        Ty::Decimal { scale, .. } => {
            let txt = match j {
                J::Number(n) => n.to_string(),
                J::String(s) => s.clone(),
                _ => return Err(derr(path, "expected decimal")),
            };
            let (u, s) = parse_decimal(&txt).map_err(|e| derr(path, e))?;
            let units = rescale_exact(u, s, *scale).ok_or_else(|| {
                derr(
                    path,
                    format!("decimal {txt} has more than {scale} fraction digits"),
                )
            })?;
            ty.check_decimal_units(units).map_err(|m| derr(path, m))?;
            Ok(Value::Dec {
                units,
                scale: *scale,
            })
        }
        Ty::Enum { values } => match j {
            J::String(s) if values.contains(s) => Ok(Value::Str(s.clone())),
            J::String(s) => Err(derr(path, format!("'{s}' is not an allowed enum value"))),
            _ => Err(derr(path, "expected enum string")),
        },
        Ty::String { .. } | Ty::Identifier { .. } | Ty::Timestamp { .. } | Ty::Date => match j {
            J::String(s) => {
                ty.check_string(s).map_err(|m| derr(path, m))?;
                Ok(Value::Str(s.clone()))
            }
            _ => Err(derr(path, "expected string")),
        },
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => {
            let m = match j {
                J::Object(m) => m,
                _ => return Err(derr(path, "expected object")),
            };
            let tag = match m.get(discriminator) {
                Some(J::String(t)) => t,
                Some(_) => {
                    return Err(derr(
                        path,
                        format!("discriminator '{discriminator}' must be a string"),
                    ));
                }
                None => {
                    return Err(derr(
                        path,
                        format!("discriminator '{discriminator}' missing"),
                    ));
                }
            };
            let case = cases
                .iter()
                .find(|c| &c.tag == tag)
                .ok_or_else(|| derr(path, format!("'{tag}' is not a case of the closed union")))?;
            let mut rest = m.clone();
            rest.remove(discriminator);
            let mut v = from_json_typed(&J::Object(rest), &case.ty, path)?;
            if let Value::Rec(r) = &mut v {
                r.insert(discriminator.clone(), Value::Str(tag.clone()));
            }
            Ok(v)
        }
        Ty::Nullable { .. } => unreachable!("handled above"),
        Ty::Record { fields, closed } => {
            let m = match j {
                J::Object(m) => m,
                _ => return Err(derr(path, "expected object")),
            };
            let mut out = BTreeMap::new();
            for f in fields {
                let p = if path.is_empty() {
                    f.name.clone()
                } else {
                    format!("{path}.{}", f.name)
                };
                if matches!(f.ty, Ty::Opaque { .. }) {
                    // Unsupported constructs are accepted as opaque payload and never read by the
                    // mapping (the type checker rejects any use), so they are not materialized.
                    if f.required && !m.contains_key(&f.name) {
                        return Err(derr(&p, "required field missing"));
                    }
                    continue;
                }
                match m.get(&f.name) {
                    None => {
                        if f.required {
                            return Err(derr(&p, "required field missing"));
                        }
                    }
                    Some(J::Null) => {
                        if !f.nullable {
                            return Err(derr(&p, "null not allowed"));
                        }
                        out.insert(f.name.clone(), Value::Null);
                    }
                    Some(x) => {
                        out.insert(f.name.clone(), from_json_typed(x, &f.ty, &p)?);
                    }
                }
            }
            if *closed {
                for k in m.keys() {
                    if !fields.iter().any(|f| &f.name == k) {
                        return Err(derr(path, format!("unknown field '{k}' in closed record")));
                    }
                }
            }
            Ok(Value::Rec(out))
        }
        Ty::Vector {
            item,
            min_len,
            max_len,
            unique,
        } => {
            let a = match j {
                J::Array(a) => a,
                _ => return Err(derr(path, "expected array")),
            };
            if (a.len() as u64) < *min_len as u64 {
                return Err(derr(path, format!("array shorter than {min_len}")));
            }
            if let Some(mx) = max_len
                && a.len() as u64 > *mx as u64
            {
                return Err(derr(path, format!("array longer than {mx}")));
            }
            let mut out = Vec::with_capacity(a.len());
            for (i, x) in a.iter().enumerate() {
                out.push(from_json_typed(x, item, &format!("{path}[{i}]"))?);
            }
            if *unique {
                for i in 0..out.len() {
                    for k in i + 1..out.len() {
                        // Numeric equality (1.5 == 1.50), the same relation the proofs use.
                        if crate::interp::val_eq(&out[i], &out[k]) {
                            return Err(derr(path, "array items must be unique"));
                        }
                    }
                }
            }
            Ok(Value::List(out))
        }
        Ty::Null => Err(derr(path, "only null allowed")),
        Ty::Ref { name } => Err(RtError::new(
            "E_UNSUPPORTED",
            path,
            format!("unresolved reference {name}"),
        )),
        Ty::Opaque { reason } => Err(RtError::new(
            "E_UNSUPPORTED",
            path,
            format!("opaque type: {reason}"),
        )),
    }
}

/// Check that an already-typed runtime value lies in the domain of `ty` (used for
/// target validity at runtime and by the witness validator).
pub fn check_value(v: &Value, ty: &Ty, path: &str) -> Result<(), RtError> {
    let e = |m: String| RtError::new("E_TARGET_INVALID", path, m);
    match (ty, v) {
        (Ty::Nullable { .. }, Value::Null) => Ok(()),
        (Ty::Nullable { of }, _) => check_value(v, of, path),
        (
            Ty::TaggedUnion {
                discriminator,
                cases,
            },
            Value::Rec(m),
        ) => {
            let Some(Value::Str(tag)) = m.get(discriminator) else {
                return Err(e(format!(
                    "discriminator '{discriminator}' missing or not a string"
                )));
            };
            let Some(case) = cases.iter().find(|c| &c.tag == tag) else {
                return Err(e(format!("'{tag}' is not a case of the closed union")));
            };
            let mut rest = m.clone();
            rest.remove(discriminator);
            check_value(&Value::Rec(rest), &case.ty, path)
        }
        (Ty::Bool, Value::Bool(_)) => Ok(()),
        (Ty::Int { min, max }, Value::Int(x)) => {
            if !crate::decimal::in_i64(*x) {
                return Err(e("outside 64-bit range".into()));
            }
            if let Some(m) = min
                && *x < *m as i128
            {
                return Err(e(format!("{x} < minimum {m}")));
            }
            if let Some(m) = max
                && *x > *m as i128
            {
                return Err(e(format!("{x} > maximum {m}")));
            }
            Ok(())
        }
        (Ty::Decimal { scale, .. }, Value::Dec { units, scale: s }) => {
            let u = rescale_exact(*units, *s, *scale)
                .ok_or_else(|| e(format!("scale {s} exceeds target scale {scale}")))?;
            ty.check_decimal_units(u).map_err(e)
        }
        (Ty::Decimal { scale, .. }, Value::Int(x)) => {
            let u = rescale_exact(*x, 0, *scale).ok_or_else(|| e("overflow".into()))?;
            ty.check_decimal_units(u).map_err(e)
        }
        (Ty::Enum { values }, Value::Str(s)) => {
            if values.contains(s) {
                Ok(())
            } else {
                Err(e(format!("'{s}' not in target enum")))
            }
        }
        (
            Ty::String { .. } | Ty::Identifier { .. } | Ty::Timestamp { .. } | Ty::Date,
            Value::Str(s),
        ) => ty.check_string(s).map_err(e),
        (Ty::Record { fields, closed }, Value::Rec(m)) => {
            for f in fields {
                if matches!(f.ty, Ty::Opaque { .. }) {
                    continue;
                }
                let p = if path.is_empty() {
                    f.name.clone()
                } else {
                    format!("{path}.{}", f.name)
                };
                match m.get(&f.name) {
                    None | Some(Value::Missing) => {
                        if f.required {
                            return Err(RtError::new(
                                "E_TARGET_INVALID",
                                &p,
                                "required field missing",
                            ));
                        }
                    }
                    Some(Value::Null) => {
                        if !f.nullable {
                            return Err(RtError::new("E_TARGET_INVALID", &p, "null not allowed"));
                        }
                    }
                    Some(x) => check_value(x, &f.ty, &p)?,
                }
            }
            if *closed {
                for k in m.keys() {
                    if !fields.iter().any(|f| &f.name == k) {
                        return Err(e(format!("unknown field '{k}'")));
                    }
                }
            }
            Ok(())
        }
        (
            Ty::Vector {
                item,
                min_len,
                max_len,
                unique,
            },
            Value::List(a),
        ) => {
            if (a.len() as u64) < *min_len as u64 {
                return Err(e("too few items".into()));
            }
            if let Some(mx) = max_len
                && a.len() as u64 > *mx as u64
            {
                return Err(e("too many items".into()));
            }
            for (i, x) in a.iter().enumerate() {
                check_value(x, item, &format!("{path}[{i}]"))?;
            }
            if *unique {
                for i in 0..a.len() {
                    for k in i + 1..a.len() {
                        if crate::interp::val_eq(&a[i], &a[k]) {
                            return Err(e("items not unique".into()));
                        }
                    }
                }
            }
            Ok(())
        }
        (Ty::Opaque { .. }, _) => Ok(()),
        (t, v) => Err(e(format!(
            "value of kind {} does not match type {}",
            v.kind(),
            t.kind_name()
        ))),
    }
}

/// Render a runtime value as JSON shaped by the target type: decimals are rendered at
/// the target scale, ints feeding decimal targets are rescaled.
pub fn to_json_typed(v: &Value, ty: &Ty) -> serde_json::Value {
    match (ty, v) {
        (Ty::Decimal { scale, .. }, Value::Dec { units, scale: s }) => {
            match rescale_exact(*units, *s, *scale) {
                Some(u) => Value::Dec {
                    units: u,
                    scale: *scale,
                }
                .to_json(),
                None => v.to_json(),
            }
        }
        (Ty::Decimal { scale, .. }, Value::Int(x)) => match rescale_exact(*x, 0, *scale) {
            Some(u) => Value::Dec {
                units: u,
                scale: *scale,
            }
            .to_json(),
            None => v.to_json(),
        },
        (Ty::Record { fields, .. }, Value::Rec(m)) => serde_json::Value::Object(
            m.iter()
                .filter(|(_, x)| **x != Value::Missing)
                .map(|(k, x)| {
                    let fty = fields.iter().find(|f| &f.name == k).map(|f| &f.ty);
                    (
                        k.clone(),
                        match fty {
                            Some(t) => to_json_typed(x, t),
                            None => x.to_json(),
                        },
                    )
                })
                .collect(),
        ),
        (Ty::Vector { item, .. }, Value::List(a)) => {
            serde_json::Value::Array(a.iter().map(|x| to_json_typed(x, item)).collect())
        }
        (Ty::Nullable { of }, _) => to_json_typed(v, of),
        (
            Ty::TaggedUnion {
                discriminator,
                cases,
            },
            Value::Rec(m),
        ) => {
            let case = match m.get(discriminator) {
                Some(Value::Str(t)) => cases.iter().find(|c| &c.tag == t),
                _ => None,
            };
            // The discriminator is not a field of the case record and renders as its string.
            match case {
                Some(c) => to_json_typed(v, &c.ty),
                None => v.to_json(),
            }
        }
        _ => v.to_json(),
    }
}
