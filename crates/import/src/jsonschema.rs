//! JSON Schema Draft 2020-12 (declared subset) and OpenAPI 3.0/3.1 payload schemas (CL-FR-03).
//!
//! Supported: object/properties/required/additionalProperties:false, string (min/maxLength,
//! pattern, format date-time/date), integer (bounds, int32/int64), number with an exact decimal
//! scale (`multipleOf: 0.01` or `x-scale`), boolean, enum/const of strings, arrays
//! (items/minItems/maxItems/uniqueItems), nullability (`type: [T, "null"]`, OAS 3.0 `nullable`),
//! local `$ref` to `$defs`/`definitions`/`components/schemas`, single-branch `allOf`.
//! Everything else is retained as an opaque type or constraint with its JSON pointer.
use crate::ImportOptions;
use contractlens_core::decimal::{parse_decimal, pow10};
use contractlens_core::diag::Diagnostic;
use contractlens_core::schema::{Annotations, Field, OpaqueConstraint, SchemaIr, SourceLoc, Ty};
use serde_json::Value;

const ANNOTATION_KEYWORDS: &[&str] = &[
    "title",
    "description",
    "examples",
    "example",
    "default",
    "$comment",
    "deprecated",
    "readOnly",
    "writeOnly",
    "$schema",
    "$id",
    "$anchor",
    "externalDocs",
    "xml",
    "discriminator",
];

struct Ctx<'a> {
    schema: SchemaIr,
    opts: &'a ImportOptions,
    nodes: usize,
    /// URIs of the approved remote documents being converted (innermost last): a local `#...`
    /// reference inside one resolves against that document, not the main one.
    remote_stack: Vec<String>,
    /// Entities created from approved remote documents, named `uri#fragment`.
    remote_entities: std::collections::BTreeSet<String>,
}

fn esc(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

impl Ctx<'_> {
    fn unsupported(&mut self, path: &str, keyword: &str, value: &Value, reason: &str) {
        self.schema.unsupported.push(OpaqueConstraint {
            path: path.into(),
            keyword: keyword.into(),
            value: value.clone(),
            reason: reason.into(),
        });
    }

    /// Register a definition of the main document; it never replaces an approved remote entity.
    fn define(&mut self, name: String, t: Ty, ptr: &str) {
        if self.remote_entities.contains(&name) {
            self.schema.diagnostics.push(Diagnostic::error(
                "REF_NAME_COLLISION",
                ptr,
                format!("definition '{name}' collides with an approved remote reference"),
            ));
            return;
        }
        self.schema.entities.insert(name, t);
    }

    /// Record every constraint keyword next to a combinator that is resolved on its own
    /// (single-branch `allOf`, nullable `oneOf`/`anyOf`): the siblings are not merged into the
    /// branch type, so they must not vanish.
    fn unsupported_siblings(
        &mut self,
        obj: &serde_json::Map<String, Value>,
        ptr: &str,
        comb: &str,
    ) {
        for (k, val) in obj {
            if k == comb
                || k == "nullable"
                || k == "$defs"
                || k == "definitions"
                || ANNOTATION_KEYWORDS.contains(&k.as_str())
                || k.starts_with("x-")
            {
                continue;
            }
            self.unsupported(
                ptr,
                k,
                val,
                &format!("keyword next to {comb} is not merged into the branch type"),
            );
        }
    }

    fn ref_type(&mut self, r: &str, ptr: &str) -> Ty {
        if r.starts_with('#')
            && let Some(base) = self.remote_stack.last().cloned()
        {
            return self.ref_type(&format!("{base}{r}"), ptr);
        }
        for pre in ["#/$defs/", "#/definitions/", "#/components/schemas/"] {
            if let Some(name) = r.strip_prefix(pre)
                && !name.contains('/')
            {
                return Ty::Ref {
                    name: name.replace("~1", "/").replace("~0", "~"),
                };
            }
        }
        if r.starts_with('#') {
            self.unsupported(
                ptr,
                "$ref",
                &Value::String(r.into()),
                "local reference outside $defs/definitions/components is not supported",
            );
            return Ty::Opaque {
                reason: format!("unsupported local $ref {r}"),
            };
        }
        // Remote reference: only owner-approved documents pinned by digest.
        let (uri, frag) = r.split_once('#').unwrap_or((r, ""));
        match self.opts.approved_refs.get(uri) {
            Some((digest, text)) => {
                let got = contractlens_core::digest::sha256(text.as_bytes());
                if &got != digest {
                    self.schema.diagnostics.push(Diagnostic::error(
                        "REF_DIGEST_MISMATCH",
                        ptr,
                        format!("approved reference {uri} has digest {got}, expected {digest}"),
                    ));
                    return Ty::Opaque {
                        reason: format!("approved $ref {uri} digest mismatch"),
                    };
                }
                let doc = match contractlens_core::srcmap::parse(text, &self.opts.limits) {
                    Ok(p) => p.value,
                    Err(d) => {
                        self.schema.diagnostics.push(Diagnostic::error(
                            "REF_PARSE",
                            ptr,
                            d.message,
                        ));
                        return Ty::Opaque {
                            reason: format!("approved $ref {uri} failed to parse"),
                        };
                    }
                };
                let target = if frag.is_empty() {
                    Some(&doc)
                } else {
                    doc.pointer(frag)
                };
                match target {
                    Some(t) => {
                        // Namespaced by document and fragment so that it can never be confused
                        // with a local definition of the same short name.
                        let name = format!("{uri}#{frag}");
                        if self.schema.entities.contains_key(&name)
                            && !self.remote_entities.contains(&name)
                        {
                            self.schema.diagnostics.push(Diagnostic::error(
                                "REF_NAME_COLLISION",
                                ptr,
                                format!("approved $ref {r} collides with a local definition named '{name}'"),
                            ));
                            return Ty::Opaque {
                                reason: format!("approved $ref {r} name collision"),
                            };
                        }
                        if self.remote_entities.insert(name.clone()) {
                            self.schema.entities.insert(
                                name.clone(),
                                Ty::Opaque {
                                    reason: "resolving".into(),
                                },
                            );
                            self.remote_stack.push(uri.to_string());
                            let (t2, _) = self.conv(&t.clone(), &name, 0);
                            self.remote_stack.pop();
                            self.schema.entities.insert(name.clone(), t2);
                        }
                        Ty::Ref { name }
                    }
                    None => Ty::Opaque {
                        reason: format!("approved $ref {r} fragment not found"),
                    },
                }
            }
            None => {
                self.schema.diagnostics.push(Diagnostic::error(
                    "REF_REMOTE_DENIED",
                    ptr,
                    format!("remote $ref '{r}' is denied by default; approve it with a pinned digest to resolve it"),
                ));
                Ty::Opaque {
                    reason: format!("remote $ref {r} denied"),
                }
            }
        }
    }

    fn annotations(&self, v: &Value) -> Annotations {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        let b = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
        Annotations {
            unit: s("x-unit"),
            dimension: s("x-dimension"),
            identity: b("x-identity"),
            pii: b("x-pii"),
            meaning: s("x-meaning"),
            authority: s("x-authority"),
            provenance: None,
            equality: s("x-equality"),
            currency_field: s("x-currency-field"),
        }
    }

    /// Convert a schema node into (type, nullable).
    fn conv(&mut self, v: &Value, ptr: &str, depth: usize) -> (Ty, bool) {
        self.nodes += 1;
        if depth > self.opts.limits.max_depth {
            self.schema.diagnostics.push(Diagnostic::error(
                "LIMIT_DEPTH",
                ptr,
                "schema nesting exceeds depth limit",
            ));
            return (
                Ty::Opaque {
                    reason: "depth limit".into(),
                },
                false,
            );
        }
        let Some(obj) = v.as_object() else {
            if v == &Value::Bool(true) {
                return (
                    Ty::Opaque {
                        reason: "unconstrained schema (true)".into(),
                    },
                    true,
                );
            }
            return (
                Ty::Opaque {
                    reason: "boolean/invalid schema".into(),
                },
                false,
            );
        };
        if let Some(Value::String(r)) = obj.get("$ref") {
            for k in obj.keys() {
                if k != "$ref"
                    && !ANNOTATION_KEYWORDS.contains(&k.as_str())
                    && !k.starts_with("x-")
                    && k != "nullable"
                {
                    self.unsupported(ptr, k, &obj[k], "keyword next to $ref is not modeled");
                }
            }
            let nullable = obj
                .get("nullable")
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            return (self.ref_type(r, ptr), nullable);
        }
        if let Some(Value::Array(all)) = obj.get("allOf")
            && all.len() == 1
        {
            self.unsupported_siblings(obj, ptr, "allOf");
            let (t, n) = self.conv(&all[0], &format!("{ptr}/allOf/0"), depth + 1);
            return (
                t,
                n || obj
                    .get("nullable")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
            );
        }
        for comb in ["oneOf", "anyOf"] {
            if let Some(Value::Array(br)) = obj.get(comb) {
                let non_null: Vec<(usize, &Value)> = br
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| b.get("type") != Some(&Value::String("null".into())))
                    .collect();
                if non_null.len() == 1 && br.len() == 2 {
                    self.unsupported_siblings(obj, ptr, comb);
                    let (t, _) = self.conv(
                        non_null[0].1,
                        &format!("{ptr}/{comb}/{}", non_null[0].0),
                        depth + 1,
                    );
                    return (t, true);
                }
                self.unsupported(
                    ptr,
                    comb,
                    &Value::Null,
                    "union types are not in the certified subset",
                );
                return (
                    Ty::Opaque {
                        reason: format!("{comb} union at {ptr}"),
                    },
                    false,
                );
            }
        }
        let mut nullable = obj
            .get("nullable")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let mut types: Vec<String> = match obj.get("type") {
            Some(Value::String(t)) => vec![t.clone()],
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => vec![],
        };
        if types.iter().any(|t| t == "null") {
            nullable = true;
            types.retain(|t| t != "null");
        }
        let mut handled: Vec<&str> = vec!["type", "nullable"];
        // enum / const of strings
        let enum_vals = match (obj.get("enum"), obj.get("const")) {
            (Some(Value::Array(a)), _) => Some(a.clone()),
            (_, Some(c)) => Some(vec![c.clone()]),
            _ => None,
        };
        let ty = if let Some(vals) = enum_vals {
            handled.extend(["enum", "const"]);
            if vals.iter().any(|x| x.is_null()) {
                nullable = true;
            }
            let strs: Vec<String> = vals
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            if strs.len() == vals.iter().filter(|x| !x.is_null()).count() && !strs.is_empty() {
                let mut s = strs;
                s.sort();
                s.dedup();
                Ty::Enum { values: s }
            } else {
                self.unsupported(
                    ptr,
                    "enum",
                    &Value::Array(vals.clone()),
                    "only string enums are modeled",
                );
                Ty::Opaque {
                    reason: "non-string enum".into(),
                }
            }
        } else if types.len() > 1 {
            self.unsupported(
                ptr,
                "type",
                &obj["type"],
                "multi-type values are not modeled",
            );
            Ty::Opaque {
                reason: "multiple JSON types".into(),
            }
        } else {
            match types.first().map(|s| s.as_str()) {
                Some("boolean") => Ty::Bool,
                Some("integer") => {
                    handled.extend([
                        "minimum",
                        "maximum",
                        "exclusiveMinimum",
                        "exclusiveMaximum",
                        "format",
                    ]);
                    let (mut min, mut max) = match obj.get("format").and_then(|f| f.as_str()) {
                        Some("int32") => (Some(i32::MIN as i64), Some(i32::MAX as i64)),
                        Some("int64") | None => (None, None),
                        Some(f) => {
                            self.unsupported(
                                ptr,
                                "format",
                                &Value::String(f.into()),
                                "integer format not modeled",
                            );
                            (None, None)
                        }
                    };
                    // Integer bounds as exact decimals; a bound that does not parse exactly or
                    // whose integer rounding does not fit i64 is retained as unsupported and
                    // leaves that side unbounded (never wrapped).
                    let mut bound = |k: &str, lower: bool| -> Option<(i64, bool)> {
                        let x = obj.get(k).filter(|x| x.is_number())?;
                        let exact = parse_decimal(&x.to_string()).ok().and_then(|(u, sc)| {
                            let d = pow10(sc)?;
                            let r = if lower {
                                -((-u).div_euclid(d))
                            } else {
                                u.div_euclid(d)
                            };
                            Some((i64::try_from(r).ok()?, u.rem_euclid(d) == 0))
                        });
                        if exact.is_none() {
                            self.unsupported(
                                ptr,
                                k,
                                x,
                                "integer bound outside the 64-bit range or not an exact decimal",
                            );
                        }
                        exact
                    };
                    let excl_bool = |k: &str| obj.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
                    let lo = |a: Option<i64>, b: Option<i64>| match (a, b) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                    let hi = |a: Option<i64>, b: Option<i64>| match (a, b) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    // An exclusive bound whose next integer leaves the 64-bit range leaves that
                    // side unbounded; the keyword is retained as unsupported, never dropped.
                    let mut dropped: Vec<&str> = vec![];
                    let mut step = |v: Option<i64>, k: &'static str| {
                        if v.is_none() {
                            dropped.push(k);
                        }
                        v
                    };
                    // ceil(m), or the next integer when exclusive (OAS 3.0 boolean form) and m is integral.
                    if let Some((c, integral)) = bound("minimum", true) {
                        let c = if excl_bool("exclusiveMinimum") && integral {
                            step(c.checked_add(1), "exclusiveMinimum")
                        } else {
                            Some(c)
                        };
                        min = lo(min, c);
                    }
                    // exclusiveMinimum m (2020-12): floor(m) + 1.
                    if let Some((f, _)) = bound("exclusiveMinimum", false) {
                        min = lo(min, step(f.checked_add(1), "exclusiveMinimum"));
                    }
                    if let Some((f, integral)) = bound("maximum", false) {
                        let f = if excl_bool("exclusiveMaximum") && integral {
                            step(f.checked_sub(1), "exclusiveMaximum")
                        } else {
                            Some(f)
                        };
                        max = hi(max, f);
                    }
                    if let Some((c, _)) = bound("exclusiveMaximum", true) {
                        max = hi(max, step(c.checked_sub(1), "exclusiveMaximum"));
                    }
                    for k in dropped {
                        let v = obj.get(k).cloned().unwrap_or(Value::Null);
                        self.unsupported(
                            ptr,
                            k,
                            &v,
                            "exclusive integer bound at the 64-bit limit is not representable",
                        );
                    }
                    Ty::Int { min, max }
                }
                Some("number") => {
                    handled.extend([
                        "minimum",
                        "maximum",
                        "multipleOf",
                        "format",
                        "exclusiveMinimum",
                        "exclusiveMaximum",
                    ]);
                    let scale = obj
                        .get("x-scale")
                        .and_then(|x| x.as_u64())
                        .map(|x| x as u32)
                        .or_else(|| {
                            obj.get("multipleOf")
                                .and_then(|m| parse_decimal(&m.to_string()).ok())
                                .and_then(|(u, s)| if u == 1 { Some(s) } else { None })
                        });
                    // multipleOf is modeled only when it is exactly the unit of the scale
                    // (10^-scale); with `x-scale` any other step stays an unmodeled constraint.
                    if let Some(m) = obj.get("multipleOf")
                        && (scale.is_none()
                            || parse_decimal(&m.to_string()).ok() != scale.map(|s| (1, s)))
                    {
                        self.unsupported(
                            ptr,
                            "multipleOf",
                            m,
                            "only multipleOf equal to 10^-scale is modeled",
                        );
                    }
                    for k in ["exclusiveMinimum", "exclusiveMaximum"] {
                        if let Some(x) = obj.get(k) {
                            self.unsupported(
                                ptr,
                                k,
                                x,
                                "exclusive decimal bounds are over-approximated as inclusive",
                            );
                        }
                    }
                    match scale {
                        Some(s) if s <= 18 => {
                            let precision = obj
                                .get("x-precision")
                                .and_then(|x| x.as_u64())
                                .map(|x| x as u32)
                                .unwrap_or(18)
                                .min(18);
                            Ty::Decimal {
                                precision,
                                scale: s,
                                min: obj.get("minimum").map(|x| x.to_string()),
                                max: obj.get("maximum").map(|x| x.to_string()),
                                max_fraction_digits: None,
                            }
                        }
                        _ => {
                            self.schema.diagnostics.push(Diagnostic::warning(
                                "NUMBER_WITHOUT_SCALE",
                                ptr,
                                "number has no declared exact decimal scale (multipleOf 10^-k or x-scale); binary floating point is not supported",
                            ));
                            Ty::Opaque {
                                reason: "number without exact decimal scale".into(),
                            }
                        }
                    }
                }
                Some("string") => {
                    handled.extend(["minLength", "maxLength", "pattern", "format"]);
                    let fmt = obj.get("format").and_then(|f| f.as_str());
                    // Keywords the chosen string kind does not carry are retained.
                    let not_carried: &[&str] =
                        if obj.get("x-identifier").is_some_and(|x| x.is_string()) {
                            &["minLength", "format"]
                        } else if matches!(fmt, Some("date-time") | Some("date")) {
                            &["minLength", "maxLength", "pattern"]
                        } else {
                            &[]
                        };
                    for k in not_carried {
                        if let Some(x) = obj.get(*k)
                            && !(*k == "minLength" && x.as_u64() == Some(0))
                        {
                            self.unsupported(
                                ptr,
                                k,
                                x,
                                "keyword is not modeled for this string kind",
                            );
                        }
                    }
                    if let Some(ns) = obj.get("x-identifier").and_then(|x| x.as_str()) {
                        Ty::Identifier {
                            namespace: ns.into(),
                            max_len: obj
                                .get("maxLength")
                                .and_then(|x| x.as_u64())
                                .map(|x| x as u32),
                            pattern: obj
                                .get("pattern")
                                .and_then(|x| x.as_str())
                                .map(String::from),
                        }
                    } else {
                        match fmt {
                            Some("date-time") => Ty::Timestamp,
                            Some("date") => Ty::Date,
                            other => {
                                if let Some(f) = other {
                                    self.unsupported(
                                        ptr,
                                        "format",
                                        &Value::String(f.into()),
                                        "string format is not validated",
                                    );
                                }
                                if let Some(p) = obj.get("pattern").and_then(|x| x.as_str())
                                    && contractlens_core::schema::pattern_matches(p, "").is_err()
                                {
                                    self.unsupported(ptr, "pattern", &Value::String(p.into()), "pattern syntax not supported (no backreferences/lookaround)");
                                }
                                let pat = obj
                                    .get("pattern")
                                    .and_then(|x| x.as_str())
                                    .map(String::from)
                                    .filter(|p| {
                                        contractlens_core::schema::pattern_matches(p, "").is_ok()
                                    });
                                Ty::String {
                                    min_len: obj
                                        .get("minLength")
                                        .and_then(|x| x.as_u64())
                                        .unwrap_or(0)
                                        as u32,
                                    max_len: obj
                                        .get("maxLength")
                                        .and_then(|x| x.as_u64())
                                        .map(|x| x as u32),
                                    pattern: pat,
                                    format: None,
                                }
                            }
                        }
                    }
                }
                Some("array") => {
                    handled.extend(["items", "minItems", "maxItems", "uniqueItems"]);
                    let item = match obj.get("items") {
                        Some(it) => {
                            let (t, n) = self.conv(it, &format!("{ptr}/items"), depth + 1);
                            if n {
                                self.unsupported(
                                    ptr,
                                    "items",
                                    &Value::Null,
                                    "nullable array items are not modeled",
                                );
                                Ty::Opaque {
                                    reason: "nullable array items".into(),
                                }
                            } else {
                                t
                            }
                        }
                        None => Ty::Opaque {
                            reason: "array without items schema".into(),
                        },
                    };
                    Ty::Vector {
                        item: Box::new(item),
                        min_len: obj.get("minItems").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                        max_len: obj
                            .get("maxItems")
                            .and_then(|x| x.as_u64())
                            .map(|x| x as u32),
                        unique: obj
                            .get("uniqueItems")
                            .and_then(|x| x.as_bool())
                            .unwrap_or(false),
                    }
                }
                Some("object") | None
                    if obj.contains_key("properties")
                        || types.first().map(|s| s.as_str()) == Some("object") =>
                {
                    handled.extend(["properties", "required", "additionalProperties"]);
                    let required: Vec<String> = obj
                        .get("required")
                        .and_then(|r| r.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut fields = vec![];
                    if let Some(Value::Object(props)) = obj.get("properties") {
                        for (k, pv) in props {
                            let pptr = format!("{ptr}/properties/{}", esc(k));
                            let (t, n) = self.conv(pv, &pptr, depth + 1);
                            let mut f = Field::new(k, t, required.contains(k), n);
                            f.annotations = self.annotations(pv);
                            if let Some(d) = pv.get("default") {
                                f.default = Some(d.clone());
                            }
                            f.source = Some(SourceLoc {
                                pointer: pptr,
                                line: None,
                            });
                            fields.push(f);
                        }
                    }
                    for r in &required {
                        if !fields.iter().any(|f| &f.name == r) {
                            self.schema.diagnostics.push(Diagnostic::warning(
                                "SCHEMA_REQUIRED_UNDECLARED",
                                ptr,
                                format!("required property '{r}' is not declared"),
                            ));
                        }
                    }
                    let closed = match obj.get("additionalProperties") {
                        Some(Value::Bool(false)) => true,
                        Some(Value::Bool(true)) | None => false,
                        Some(other) => {
                            self.unsupported(
                                ptr,
                                "additionalProperties",
                                other,
                                "typed additional properties are not modeled",
                            );
                            false
                        }
                    };
                    Ty::Record { fields, closed }
                }
                Some(t) => {
                    self.unsupported(ptr, "type", &Value::String(t.into()), "unknown type");
                    Ty::Opaque {
                        reason: format!("type {t}"),
                    }
                }
                None => Ty::Opaque {
                    reason: "schema without type".into(),
                },
            }
        };
        for (k, val) in obj {
            if handled.contains(&k.as_str())
                || ANNOTATION_KEYWORDS.contains(&k.as_str())
                || k.starts_with("x-")
                || k == "$defs"
                || k == "definitions"
            {
                continue;
            }
            if k == "allOf" {
                // Reached only with several branches (one branch is resolved above): the
                // conjunction is not merged into the type.
                self.unsupported(
                    ptr,
                    k,
                    val,
                    "allOf with several branches is not merged; its constraints are not modeled",
                );
                continue;
            }
            self.unsupported(ptr, k, val, "keyword not modeled; retained");
        }
        (ty, nullable)
    }
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    openapi: bool,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    let parsed = contractlens_core::srcmap::parse(text, &opts.limits).map_err(|d| vec![d])?;
    let doc = parsed.value;
    let (format, version) = if openapi {
        let v = doc
            .get("openapi")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !(v.starts_with("3.0") || v.starts_with("3.1")) {
            return Err(vec![Diagnostic::error(
                "OPENAPI_VERSION",
                "/openapi",
                format!("unsupported OpenAPI version '{v}' (3.0/3.1 supported)"),
            )]);
        }
        ("openapi", v)
    } else {
        (
            "jsonschema",
            doc.get("$schema")
                .and_then(|v| v.as_str())
                .unwrap_or("2020-12")
                .to_string(),
        )
    };
    let mut ctx = Ctx {
        schema: SchemaIr::new(name, format, &version, digest.to_string()),
        opts,
        nodes: 0,
        remote_stack: vec![],
        remote_entities: Default::default(),
    };
    if openapi {
        if let Some(Value::Object(schemas)) = doc.pointer("/components/schemas") {
            for (k, v) in schemas {
                let ptr = format!("/components/schemas/{}", esc(k));
                let (t, _) = ctx.conv(v, &ptr, 0);
                ctx.define(k.clone(), t, &ptr);
            }
        }
        if let Some(Value::Object(paths)) = doc.get("paths") {
            for (p, item) in paths {
                let Some(ops) = item.as_object() else {
                    continue;
                };
                for (method, op) in ops {
                    let opid = op
                        .get("operationId")
                        .and_then(|x| x.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| format!("{method}{}", p.replace(['/', '{', '}'], "_")));
                    let base = format!("/paths/{}/{method}", esc(p));
                    if let Some(s) = op.pointer("/requestBody/content/application~1json/schema")
                        && s.get("$ref").is_none()
                    {
                        let (t, _) = ctx.conv(
                            s,
                            &format!("{base}/requestBody/content/application~1json/schema"),
                            0,
                        );
                        ctx.define(format!("{opid}_request"), t, &base);
                    }
                    if let Some(Value::Object(resps)) = op.get("responses") {
                        for (code, r) in resps {
                            if let Some(s) = r.pointer("/content/application~1json/schema")
                                && s.get("$ref").is_none()
                            {
                                let (t, _) = ctx.conv(
                                    s,
                                    &format!(
                                        "{base}/responses/{code}/content/application~1json/schema"
                                    ),
                                    0,
                                );
                                ctx.define(format!("{opid}_response_{code}"), t, &base);
                            }
                        }
                    }
                }
            }
        }
    } else {
        for defs in ["$defs", "definitions"] {
            if let Some(Value::Object(d)) = doc.get(defs) {
                for (k, v) in d {
                    let ptr = format!("/{defs}/{}", esc(k));
                    let (t, _) = ctx.conv(v, &ptr, 0);
                    ctx.define(k.clone(), t, &ptr);
                }
            }
        }
        let root_name = doc
            .get("title")
            .and_then(|t| t.as_str())
            .map(|s| s.replace(' ', ""))
            .unwrap_or_else(|| "Root".into());
        if doc.get("type").is_some() || doc.get("properties").is_some() || doc.get("$ref").is_some()
        {
            let (t, _) = ctx.conv(&doc, "", 0);
            ctx.define(root_name.clone(), t, "");
            ctx.schema.root = Some(root_name);
        }
    }
    if ctx.schema.entities.is_empty() {
        return Err(vec![Diagnostic::error(
            "SCHEMA_EMPTY",
            "",
            "no schema entities found",
        )]);
    }
    let _ = ctx.nodes;
    Ok(crate::finish(ctx.schema))
}
