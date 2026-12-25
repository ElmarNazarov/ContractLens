//! JSON Schema Draft 2020-12 (declared subset) and OpenAPI 3.0/3.1 payload schemas (CL-FR-03).
//!
//! Supported: object/properties/required/additionalProperties:false, string (min/maxLength,
//! pattern, format date-time/date), integer (bounds, int32/int64), number with an exact decimal
//! scale (`multipleOf: 0.01` or `x-scale`), boolean, enum/const of strings, arrays
//! (items/minItems/maxItems/uniqueItems), nullability (`type: [T, "null"]`; OAS 3.0 `nullable`
//! only in OpenAPI 3.0 documents, on a schema that declares `type` and is not a `$ref`),
//! local `$ref` to `$defs`/`definitions`/`components/schemas`, single-branch `allOf`,
//! `deprecated`, and `oneOf`/`anyOf` of object schemas told apart by one required string
//! property (a tagged union). A field or an array item is nullable when all of its keywords accept `null`,
//! also through references; when that is not known it is widened and retained. A `pattern` is kept when it is in the
//! certified regex subset, with its JSON Schema search semantics; one that is a single anchored,
//! repeated character class becomes a charset with length bounds. Everything else is retained as
//! an opaque type or constraint with its JSON pointer. Fields and diagnostics carry the source line of their pointer.
//!
//! OpenAPI payloads: request bodies and responses (also through local `components/requestBodies`,
//! `components/responses` and `components/pathItems` references) whose media type is
//! `application/json` or any `+json` type, parameters ignored. Other media types and unresolved
//! references are retained as unsupported. `readOnly`/`writeOnly` properties are present in only
//! one direction: they are modeled as optional and retained as unsupported.
//!
//! Entity names are distinct: a definition, generated payload name or root title that would
//! reuse a taken name gets a deterministic `name_2`, `name_3`, ... and a `SCHEMA_NAME_COLLISION`
//! warning; references resolve to the definition they point at.
use crate::ImportOptions;
use contractlens_core::decimal::{parse_decimal, pow10};
use contractlens_core::diag::{Diagnostic, Span};
use contractlens_core::schema::{
    Annotations, Field, MAX_EXPANDED_NODES, OpaqueConstraint, SchemaIr, SourceLoc, Ty, UnionCase,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The document kind, which decides the meaning of OAS 3.0 `nullable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialect {
    Oas30,
    Oas31,
    JsonSchema,
}

impl Dialect {
    fn of(doc: &Value) -> Dialect {
        match doc.get("openapi").and_then(|v| v.as_str()) {
            Some(v) if v.starts_with("3.0") => Dialect::Oas30,
            Some(v) if v.starts_with("3.1") => Dialect::Oas31,
            _ => Dialect::JsonSchema,
        }
    }
}

/// HTTP methods of an OpenAPI path item.
const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Media types whose payload is JSON: `application/json` and any `+json` type, parameters
/// (`; charset=utf-8`) ignored.
fn is_json_media_type(mt: &str) -> bool {
    let base = mt
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    base == "application/json" || (base.contains('/') && base.ends_with("+json"))
}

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
    /// Dialect of the main document.
    dialect: Dialect,
    /// Source spans of the main document by JSON pointer.
    spans: contractlens_core::srcmap::Parsed,
    /// URIs of the approved remote documents being converted (innermost last): a local `#...`
    /// reference inside one resolves against that document, not the main one.
    remote_stack: Vec<String>,
    /// Approved remote documents that were parsed: dialect and source spans.
    remote_docs: BTreeMap<String, (Dialect, contractlens_core::srcmap::Parsed)>,
    /// Entities created from approved remote documents, named `uri#fragment`.
    remote_entities: BTreeSet<String>,
    /// Entity names of the main document's definitions by reference (`#/$defs/Name`, ...).
    names: BTreeMap<String, String>,
    /// The main document: union branches given by `$ref` are read from it.
    doc: &'a Value,
    /// Pointers of the definitions being read as union branches (a branch that contains its
    /// own union is recursive and stays opaque).
    union_stack: Vec<String>,
    /// Union branches already read, by definition pointer.
    branch_cache: BTreeMap<String, Option<Ty>>,
}

/// Schemas visited to find out whether one schema accepts `null`.
const MAX_NULL_VISITS: usize = 1000;

/// What a schema says about the value `null`. A schema refuses only what one of its keywords refuses,
/// so one that says nothing about null accepts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Null {
    Yes,
    No,
    /// It depends on a keyword or a reference that is not looked into.
    Unknown,
}

impl Null {
    /// Every part has to accept null.
    fn all(parts: &[Null]) -> Null {
        [Null::No, Null::Unknown]
            .into_iter()
            .find(|n| parts.contains(n))
            .unwrap_or(Null::Yes)
    }

    /// One of the branches has to accept null; with `exactly_one` (`oneOf`) no other may.
    fn any(branches: &[Null], exactly_one: bool) -> Null {
        let accepting = branches.iter().filter(|n| **n == Null::Yes).count();
        if exactly_one && accepting > 1 {
            Null::No
        } else if accepting > 0 && !exactly_one {
            Null::Yes
        } else if branches.contains(&Null::Unknown) {
            Null::Unknown
        } else if accepting > 0 {
            Null::Yes
        } else {
            Null::No
        }
    }
}

const RECURSIVE: &str = "contains this union (recursive)";

/// Local definition pointer and definition name of a `$ref`.
fn local_def(r: &str) -> Option<(String, String)> {
    ["#/$defs/", "#/definitions/", "#/components/schemas/"]
        .iter()
        .find_map(|pre| r.strip_prefix(pre))
        .filter(|n| !n.contains('/'))
        .map(|n| (r[1..].to_string(), n.replace("~1", "/").replace("~0", "~")))
}

/// The string type of a pattern and length bounds. A pattern that is one repeated character class
/// is a charset with length bounds, which the proofs can use; it is kept as a pattern when its
/// bounds and the declared ones exclude each other.
fn string_type(pattern: Option<String>, min_len: u32, max_len: Option<u32>) -> Ty {
    if let Some((class, lo, hi)) = pattern
        .as_deref()
        .and_then(contractlens_core::regex_subset::repeated_class)
    {
        let lo = lo.max(min_len);
        let hi = hi.into_iter().chain(max_len).min();
        if hi.is_none_or(|h| lo <= h) {
            return Ty::String {
                min_len: lo,
                max_len: hi,
                pattern: None,
                format: None,
                charset: Some(class),
            };
        }
    }
    Ty::String {
        min_len,
        max_len,
        pattern,
        format: None,
        charset: None,
    }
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

    /// Register a definition of the main document; it never replaces an approved remote entity
    /// (names are made distinct beforehand, see [`Ctx::fresh`]).
    fn define(&mut self, name: String, t: Ty, ptr: &str) {
        if self.remote_entities.contains(&name) || self.schema.entities.contains_key(&name) {
            let other = if self.remote_entities.contains(&name) {
                "an approved remote reference"
            } else {
                "another entity"
            };
            self.schema.diagnostics.push(Diagnostic::error(
                "REF_NAME_COLLISION",
                ptr,
                format!("definition '{name}' collides with {other}"),
            ));
            return;
        }
        self.schema.entities.insert(name, t);
    }

    /// A name for a new entity that no definition or entity uses: `base` when free, else
    /// `base_2`, ... with a `SCHEMA_NAME_COLLISION` warning.
    fn fresh(&mut self, base: &str, ptr: &str) -> String {
        let n = crate::fresh_name(base, &|x: &str| {
            self.schema.entities.contains_key(x) || self.names.values().any(|v| v == x)
        });
        if n != base {
            self.schema.diagnostics.push(Diagnostic::warning(
                "SCHEMA_NAME_COLLISION",
                ptr,
                format!("entity name '{base}' is already taken; '{ptr}' is entity '{n}'"),
            ));
        }
        n
    }

    /// Source span of a pointer: `uri#/pointer` for approved remote documents, otherwise a
    /// pointer into the main document.
    fn span(&self, ptr: &str) -> Option<Span> {
        match ptr.split_once('#') {
            Some((uri, frag)) => self.remote_docs.get(uri).and_then(|d| d.1.span_of(frag)),
            None => self.spans.span_of(ptr),
        }
    }

    /// Dialect of the document being converted.
    fn dialect(&self) -> Dialect {
        match self.remote_stack.last() {
            Some(uri) => self
                .remote_docs
                .get(uri)
                .map_or(Dialect::JsonSchema, |d| d.0),
            None => self.dialect,
        }
    }

    /// OAS 3.0 `nullable`: honoured only in an OpenAPI 3.0 document, on a schema that declares
    /// `type` itself and is not a `$ref` (OAS 3.0.3). Anywhere else it is not a keyword (null is
    /// rejected), so the type is not widened and a `nullable: true` is retained as unsupported.
    /// Whether null is accepted is decided in [`Ctx::null_of`].
    fn nullable_keyword(&mut self, obj: &serde_json::Map<String, Value>, ptr: &str) {
        let Some(v) = obj.get("nullable") else {
            return;
        };
        let dialect = self.dialect();
        if dialect != Dialect::Oas30 {
            self.schema.diagnostics.push(Diagnostic::warning(
                "SCHEMA_NULLABLE_DIALECT",
                ptr,
                "`nullable` is an OpenAPI 3.0 keyword; OpenAPI 3.1 and JSON Schema do not widen the type (use type: [T, \"null\"])",
            ));
        }
        if dialect == Dialect::Oas30
            && !obj.contains_key("$ref")
            && obj.contains_key("type")
            && v.is_boolean()
        {
            return;
        }
        if v != &Value::Bool(false) {
            let reason = if dialect != Dialect::Oas30 {
                "`nullable` is not a keyword of this dialect; null stays rejected"
            } else if obj.contains_key("$ref") {
                "`nullable` next to `$ref` is ignored in OpenAPI 3.0"
            } else {
                "`nullable` without `type` in the same schema does not widen it (OpenAPI 3.0.3)"
            };
            self.unsupported(ptr, "nullable", v, reason);
        }
    }

    /// A `maxLength`/`maxItems` facet: a value beyond `u32` is unbounded and retained.
    fn max_facet(
        &mut self,
        obj: &serde_json::Map<String, Value>,
        k: &str,
        ptr: &str,
    ) -> Option<u32> {
        let x = obj.get(k)?;
        match x.as_u64().map(u32::try_from) {
            Some(Ok(n)) => Some(n),
            _ => {
                self.unsupported(
                    ptr,
                    k,
                    x,
                    "facet beyond the modeled 32-bit range: left unbounded",
                );
                None
            }
        }
    }

    /// A `minLength`/`minItems` facet: a value beyond `u32` is clamped to `u32::MAX` and retained.
    fn min_facet(&mut self, obj: &serde_json::Map<String, Value>, k: &str, ptr: &str) -> u32 {
        let Some(x) = obj.get(k) else {
            return 0;
        };
        match x.as_u64().map(u32::try_from) {
            Some(Ok(n)) => n,
            Some(Err(_)) => {
                self.unsupported(
                    ptr,
                    k,
                    x,
                    "facet beyond the modeled 32-bit range: clamped to 4294967295",
                );
                u32::MAX
            }
            None => {
                self.unsupported(ptr, k, x, "facet is not a non-negative integer");
                0
            }
        }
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

    /// The type of a `$ref`. `depth` is the nesting depth of the referring schema: it carries
    /// over into approved remote documents, so a chain of remote references is bounded by the
    /// depth limit like nesting is.
    fn ref_type(&mut self, r: &str, ptr: &str, depth: usize) -> Ty {
        if r.starts_with('#')
            && let Some(base) = self.remote_stack.last().cloned()
        {
            return self.ref_type(&format!("{base}{r}"), ptr, depth);
        }
        for pre in ["#/$defs/", "#/definitions/", "#/components/schemas/"] {
            if let Some(name) = r.strip_prefix(pre)
                && !name.contains('/')
            {
                // A reference to a definition that does not exist keeps its pointer as name, so
                // it can never resolve to a different definition of the same short name; the
                // reference check reports it as unresolved.
                return Ty::Ref {
                    name: self.names.get(r).cloned().unwrap_or_else(|| r.to_string()),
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
                if !self.remote_docs.contains_key(uri) {
                    match contractlens_core::srcmap::parse(text, &self.opts.limits) {
                        Ok(p) => {
                            self.remote_docs
                                .insert(uri.to_string(), (Dialect::of(&p.value), p));
                        }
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
                    }
                }
                let doc = &self.remote_docs[uri].1.value;
                let target = if frag.is_empty() {
                    Some(doc)
                } else {
                    doc.pointer(frag)
                };
                match target.cloned() {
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
                            let (t2, _) = self.conv(&t, &name, depth + 1);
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

    /// The record type of a union branch: an inline object schema or a local `$ref` to one.
    /// `None` when the branch is anything else. A branch without `type` accepts null as well; that is
    /// part of what the whole union says about null ([`Ctx::null_state`]).
    fn union_branch(&mut self, v: &Value, ptr: &str, depth: usize) -> Option<Ty> {
        let plain = |o: &serde_json::Map<String, Value>| {
            o.contains_key("properties")
                && o.get("type").is_none_or(|t| t == "object")
                && ![
                    "$ref", "allOf", "oneOf", "anyOf", "not", "if", "enum", "const",
                ]
                .iter()
                .any(|k| o.contains_key(*k))
                && o.get("nullable") != Some(&Value::Bool(true))
        };
        let Some(Value::String(r)) = v.get("$ref") else {
            if !v.as_object().is_some_and(plain) {
                return None;
            }
            return match self.conv(v, ptr, depth + 1) {
                (t @ Ty::Record { .. }, _) => Some(t),
                _ => None,
            };
        };
        // A branch that adds keywords next to its reference is not just the definition.
        let alone = v.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| k == "$ref" || ANNOTATION_KEYWORDS.contains(&k.as_str()))
        });
        if !alone || !self.remote_stack.is_empty() {
            return None;
        }
        let (def, _) = local_def(r)?;
        if let Some(t) = self.branch_cache.get(&def) {
            return t.clone();
        }
        if self.union_stack.contains(&def) {
            return None;
        }
        let doc = self.doc;
        let node = doc.pointer(&def)?;
        if !node.as_object().is_some_and(plain) {
            return None;
        }
        self.union_stack.push(def.clone());
        // The definition is converted (and its constraints are recorded) on its own as well.
        let (u, d) = (self.schema.unsupported.len(), self.schema.diagnostics.len());
        let (t, _) = self.conv(node, &def, depth + 1);
        self.schema.unsupported.truncate(u);
        // A union cut here because it is recursive is complete in the definition's own
        // conversion, so only this conversion can report it.
        let cut: Vec<Diagnostic> = self
            .schema
            .diagnostics
            .split_off(d)
            .into_iter()
            .filter(|x| x.code == "UNION_NOT_TAGGED" && x.message.contains(RECURSIVE))
            .collect();
        self.schema.diagnostics.extend(cut);
        self.union_stack.pop();
        let t = Some(t).filter(|t| matches!(t, Ty::Record { .. }));
        self.branch_cache.insert(def, t.clone());
        t
    }

    /// Read `branches` (no `null` branch) of a `oneOf`/`anyOf` as a closed tagged union, or say
    /// why they are not one. The branches must be object schemas that each require the same
    /// string property with values no other branch accepts: then a value matches at most one
    /// branch, the one its tag names, and `oneOf` and `anyOf` mean the same.
    fn tagged_union(
        &mut self,
        obj: &serde_json::Map<String, Value>,
        branches: &[(usize, &Value)],
        ptr: &str,
        comb: &str,
        depth: usize,
    ) -> Result<Ty, String> {
        let disc = obj.get("discriminator");
        let named = disc
            .and_then(|d| d.get("propertyName"))
            .and_then(Value::as_str);
        if disc.is_some() && named.is_none() {
            return Err("the discriminator names no property".into());
        }
        // Explicit OpenAPI mapping: tag -> definition pointer.
        let mut mapping: Vec<(String, String)> = vec![];
        if let Some(m) = disc
            .and_then(|d| d.get("mapping"))
            .and_then(Value::as_object)
        {
            for (tag, to) in m {
                let to = to.as_str().unwrap_or("");
                let def = local_def(to)
                    .map(|x| x.0)
                    .unwrap_or_else(|| format!("/components/schemas/{}", esc(to)));
                mapping.push((tag.clone(), def));
            }
        }
        let mut recs = vec![];
        for (i, b) in branches {
            let t = self
                .union_branch(b, &format!("{ptr}/{comb}/{i}"), depth)
                .ok_or_else(|| {
                    let recursive = b
                        .get("$ref")
                        .and_then(Value::as_str)
                        .and_then(local_def)
                        .is_some_and(|(def, _)| self.union_stack.contains(&def));
                    if recursive {
                        format!("branch {i} {RECURSIVE}")
                    } else {
                        format!("branch {i} is not a plain object schema")
                    }
                })?;
            let Ty::Record { fields, closed } = t else {
                return Err(format!("branch {i} is not an object schema"));
            };
            let def = b.get("$ref").and_then(Value::as_str).and_then(local_def);
            recs.push((*i, fields, closed, def));
        }
        if let Some((tag, def)) = mapping.iter().find(|(_, d)| {
            !recs
                .iter()
                .any(|(_, _, _, r)| r.as_ref().is_some_and(|r| &r.0 == d))
        }) {
            return Err(format!(
                "discriminator mapping '{tag}' names '{def}', which is not a branch"
            ));
        }
        // Tag values of one branch under discriminator `p`.
        let tags_of = |p: &str,
                       fields: &[Field],
                       def: &Option<(String, String)>|
         -> Result<Vec<String>, String> {
            let f = fields
                .iter()
                .find(|f| f.name == p)
                .ok_or_else(|| format!("does not declare '{p}'"))?;
            if !f.required || f.nullable {
                return Err(format!("does not require '{p}'"));
            }
            if f.annotations != Annotations::default() {
                return Err(format!("annotates '{p}', which a union tag cannot carry"));
            }
            let mapped: Vec<String> = def
                .iter()
                .flat_map(|(d, _)| mapping.iter().filter(move |m| &m.1 == d))
                .map(|m| m.0.clone())
                .collect();
            match &f.ty {
                Ty::Enum { values } => {
                    if mapped.iter().any(|m| !values.contains(m))
                        || (!mapped.is_empty() && mapped.len() != values.len())
                    {
                        return Err(format!(
                            "the discriminator mapping and the values of '{p}' disagree"
                        ));
                    }
                    Ok(values.clone())
                }
                // OpenAPI: without an explicit mapping the tag is the schema name.
                t if named.is_some() && *t == Ty::string() => match (mapped.is_empty(), def) {
                    (false, _) => Ok(mapped),
                    (true, Some((_, name))) => Ok(vec![name.clone()]),
                    (true, None) => Err(format!("gives '{p}' no fixed value")),
                },
                _ => Err(format!("gives '{p}' no fixed string value")),
            }
        };
        let cases_for = |p: &str| -> Result<Vec<UnionCase>, String> {
            let mut cases: Vec<UnionCase> = vec![];
            for (i, fields, closed, def) in &recs {
                let tags = tags_of(p, fields, def).map_err(|e| format!("branch {i} {e}"))?;
                for tag in tags {
                    if tag.is_empty() {
                        return Err(format!("branch {i} has an empty tag"));
                    }
                    if cases.iter().any(|c| c.tag == tag) {
                        return Err(format!("tag '{tag}' selects more than one branch"));
                    }
                    cases.push(UnionCase {
                        tag,
                        ty: Ty::Record {
                            fields: fields.iter().filter(|f| f.name != p).cloned().collect(),
                            closed: *closed,
                        },
                    });
                }
            }
            cases.sort_by(|a, b| a.tag.cmp(&b.tag));
            Ok(cases)
        };
        let (discriminator, cases) = match named {
            Some(p) => (p.to_string(), cases_for(p)?),
            None => {
                let mut found: Vec<(String, Vec<UnionCase>)> = recs[0]
                    .1
                    .iter()
                    .filter_map(|f| Some((f.name.clone(), cases_for(&f.name).ok()?)))
                    .collect();
                match found.len() {
                    1 => found.remove(0),
                    0 => return Err("no required string property tells the branches apart".into()),
                    _ => return Err("several properties could be the discriminator".into()),
                }
            }
        };
        let t = Ty::TaggedUnion {
            discriminator,
            cases,
        };
        if contractlens_core::typecheck::type_nodes(&t) > MAX_EXPANDED_NODES {
            return Err("the union has too many nodes".into());
        }
        if let Some((p, m)) = t.structure_errors().first() {
            return Err(format!("{p}: {m}"));
        }
        Ok(t)
    }

    /// The IR pattern of the schema's `pattern` keyword. A pattern outside the certified regex
    /// subset is retained as an unsupported constraint.
    fn pattern(&mut self, obj: &serde_json::Map<String, Value>, ptr: &str) -> Option<String> {
        let v = obj.get("pattern")?;
        let ir = v
            .as_str()
            .ok_or_else(|| "pattern is not a string".to_string())
            .and_then(contractlens_core::regex_subset::from_ecma_search)
            .and_then(|p| contractlens_core::schema::pattern_matches(&p, "").map(|_| p));
        match ir {
            Ok(p) => Some(p),
            Err(e) => {
                self.unsupported(
                    ptr,
                    "pattern",
                    v,
                    &format!("pattern outside the certified regex subset: {e}"),
                );
                None
            }
        }
    }

    /// The document that references inside the schema being converted resolve against, and its
    /// URI when it is an approved remote one.
    fn null_scope(&self) -> Option<&str> {
        self.remote_stack.last().map(String::as_str)
    }

    /// Whether the schema accepts `null`. Approved remote documents it refers to are read first.
    fn null_state(&mut self, v: &Value) -> Null {
        loop {
            let mut unread = None;
            let n = self.null_of(v, self.null_scope(), &mut { MAX_NULL_VISITS }, &mut unread);
            match unread {
                Some(uri) if self.load_remote(&uri) => {}
                _ => return n,
            }
        }
    }

    /// Parse an approved remote document whose digest matches; false when it is unusable, which
    /// [`Ctx::ref_type`] reports.
    fn load_remote(&mut self, uri: &str) -> bool {
        if let Some((digest, text)) = self.opts.approved_refs.get(uri)
            && &contractlens_core::digest::sha256(text.as_bytes()) == digest
            && let Ok(p) = contractlens_core::srcmap::parse(text, &self.opts.limits)
        {
            self.remote_docs
                .insert(uri.to_string(), (Dialect::of(&p.value), p));
            return true;
        }
        false
    }

    /// The schema a `$ref` names and the approved remote document it is in, resolved like
    /// [`Ctx::ref_type`] does. `None` when that gives no type either; `unread` names an approved
    /// document that has to be parsed first.
    fn null_target<'b>(
        &'b self,
        r: &'b str,
        scope: Option<&'b str>,
        unread: &mut Option<String>,
    ) -> Option<(&'b Value, Option<&'b str>)> {
        let (uri, frag) = match (r.strip_prefix('#'), scope) {
            (Some(_), None) => {
                let (ptr, _) = local_def(r)?;
                return Some((self.doc.pointer(&ptr)?, None));
            }
            (Some(frag), Some(uri)) => (uri, frag),
            (None, _) => r.split_once('#').unwrap_or((r, "")),
        };
        let Some((_, p)) = self.remote_docs.get(uri) else {
            if self.opts.approved_refs.contains_key(uri) {
                *unread = Some(uri.to_string());
            }
            return None;
        };
        Some((p.value.pointer(frag)?, Some(uri)))
    }

    /// [`Ctx::null_state`] of a schema in the document `scope`: every keyword that is present has
    /// to accept `null`, so the result is the conjunction of what each of them says. `budget`
    /// bounds the schemas visited (references may be cyclic).
    fn null_of(
        &self,
        v: &Value,
        scope: Option<&str>,
        budget: &mut usize,
        unread: &mut Option<String>,
    ) -> Null {
        let Some(left) = budget.checked_sub(1) else {
            return Null::Unknown;
        };
        *budget = left;
        let obj = match v {
            Value::Object(o) => o,
            Value::Bool(true) => return Null::Yes,
            _ => return Null::No,
        };
        let dialect = match scope {
            Some(uri) => self
                .remote_docs
                .get(uri)
                .map_or(Dialect::JsonSchema, |d| d.0),
            None => self.dialect,
        };
        let yes = |b: bool| if b { Null::Yes } else { Null::No };
        let mut all: Vec<Null> = vec![];
        if let Some(t) = obj.get("type") {
            let named = t == "null" || t.as_array().is_some_and(|a| a.iter().any(|x| x == "null"));
            let keyword =
                dialect == Dialect::Oas30 && obj.get("nullable") == Some(&Value::Bool(true));
            all.push(yes(named || keyword));
        }
        if let Some(e) = obj.get("enum") {
            all.push(match e.as_array() {
                Some(a) => yes(a.contains(&Value::Null)),
                None => Null::Unknown,
            });
        }
        if let Some(c) = obj.get("const") {
            // OpenAPI 3.0 has no `const`, so it cannot refuse null there.
            all.push(if dialect == Dialect::Oas30 {
                Null::Unknown
            } else {
                yes(c.is_null())
            });
        }
        if ["if", "$dynamicRef", "$recursiveRef"]
            .iter()
            .any(|k| obj.contains_key(*k))
        {
            all.push(Null::Unknown);
        }
        if let Some(n) = obj.get("not") {
            all.push(match self.null_of(n, scope, budget, unread) {
                Null::Yes => Null::No,
                Null::No => Null::Yes,
                Null::Unknown => Null::Unknown,
            });
        }
        for comb in ["allOf", "oneOf", "anyOf"] {
            let Some(branches) = obj.get(comb) else {
                continue;
            };
            let r: Vec<Null> = branches
                .as_array()
                .into_iter()
                .flatten()
                .map(|b| self.null_of(b, scope, budget, unread))
                .collect();
            all.push(match comb {
                "allOf" => Null::all(&r),
                _ => Null::any(&r, comb == "oneOf"),
            });
        }
        let own = Null::all(&all);
        let Some(r) = obj.get("$ref") else {
            return own;
        };
        let target = r
            .as_str()
            .and_then(|r| self.null_target(r, scope, unread))
            .map_or(Null::Unknown, |(t, scope)| {
                self.null_of(t, scope, budget, unread)
            });
        // Keywords next to `$ref` count in some dialects only (not in OpenAPI 3.0 and in JSON
        // Schema before 2019-09), so the result is known only when they change nothing.
        match Null::all(&[target, own]) {
            n if n == target => n,
            _ => Null::Unknown,
        }
    }

    /// Convert a schema node into (type, nullable). When it is not known whether the schema
    /// accepts null, the value is nullable (wider, sound for sources) and the open question is
    /// retained as an unsupported constraint (target validity stays unknown).
    fn conv(&mut self, v: &Value, ptr: &str, depth: usize) -> (Ty, bool) {
        let before = self.schema.unsupported.len();
        let t = self.conv_type(v, ptr, depth);
        let null = self.null_state(v);
        if null == Null::Unknown
            && !self.schema.unsupported[before..]
                .iter()
                .any(|u| u.path == ptr)
        {
            self.unsupported(
                ptr,
                "null",
                &Value::Null,
                "whether null is accepted depends on keywords that are not modeled",
            );
        }
        (t, matches!(null, Null::Yes | Null::Unknown))
    }

    /// A mapping is about records. When a whole record may be null, that is reported: a field that
    /// refers to the record is nullable, the record itself has no place for it.
    fn null_record(&mut self, v: &Value, t: &Ty, ptr: &str) {
        if matches!(t, Ty::Record { .. } | Ty::TaggedUnion { .. })
            && (v.get("type").is_some() || v.get("properties").is_none())
            && self.null_state(v) == Null::Yes
        {
            self.schema.diagnostics.push(Diagnostic::warning(
                contractlens_core::schema::RECORD_NULLABLE,
                ptr,
                "the whole record may be null; null in place of a mapped record is not modeled and is refused at run time",
            ));
        }
    }

    /// The type of a schema node, apart from null.
    fn conv_type(&mut self, v: &Value, ptr: &str, depth: usize) -> Ty {
        if depth > self.opts.limits.max_depth {
            self.schema.diagnostics.push(Diagnostic::error(
                "LIMIT_DEPTH",
                ptr,
                "schema nesting exceeds depth limit",
            ));
            return Ty::Opaque {
                reason: "depth limit".into(),
            };
        }
        let Some(obj) = v.as_object() else {
            if v == &Value::Bool(true) {
                return Ty::Opaque {
                    reason: "unconstrained schema (true)".into(),
                };
            }
            return Ty::Opaque {
                reason: "boolean/invalid schema".into(),
            };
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
            self.nullable_keyword(obj, ptr);
            return self.ref_type(r, ptr, depth);
        }
        if let Some(Value::Array(all)) = obj.get("allOf")
            && all.len() == 1
        {
            self.unsupported_siblings(obj, ptr, "allOf");
            self.nullable_keyword(obj, ptr);
            return self.conv(&all[0], &format!("{ptr}/allOf/0"), depth + 1).0;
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
                    self.nullable_keyword(obj, ptr);
                    let ptr = format!("{ptr}/{comb}/{}", non_null[0].0);
                    return self.conv(non_null[0].1, &ptr, depth + 1).0;
                }
                let null_branches = br.len() - non_null.len();
                let why = if non_null.len() > 1 && null_branches <= 1 {
                    let (u, d) = (self.schema.unsupported.len(), self.schema.diagnostics.len());
                    match self.tagged_union(obj, &non_null, ptr, comb, depth) {
                        Ok(t) => {
                            // `type: object` next to the union says nothing new.
                            let mut rest = obj.clone();
                            if rest.get("type") == Some(&Value::String("object".into())) {
                                rest.remove("type");
                            }
                            self.unsupported_siblings(&rest, ptr, comb);
                            self.nullable_keyword(obj, ptr);
                            return t;
                        }
                        Err(e) => {
                            // Nothing of the branches is kept: the whole union is opaque.
                            self.schema.unsupported.truncate(u);
                            self.schema.diagnostics.truncate(d);
                            e
                        }
                    }
                } else {
                    "the branches are not distinct object schemas".to_string()
                };
                self.schema.diagnostics.push(Diagnostic::warning(
                    "UNION_NOT_TAGGED",
                    ptr,
                    format!("{comb} is kept opaque: {why}"),
                ));
                self.unsupported(
                    ptr,
                    comb,
                    &Value::Null,
                    "union without an unambiguous discriminator is not in the certified subset",
                );
                return Ty::Opaque {
                    reason: format!("{comb} union at {ptr}"),
                };
            }
        }
        self.nullable_keyword(obj, ptr);
        let mut types: Vec<String> = match obj.get("type") {
            Some(Value::String(t)) => vec![t.clone()],
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => vec![],
        };
        types.retain(|t| t != "null");
        let mut handled: Vec<&str> = vec!["type", "nullable"];
        // enum / const of strings
        let enum_vals = match (obj.get("enum"), obj.get("const")) {
            // Both keywords apply: the values that satisfy the two of them.
            (Some(Value::Array(a)), Some(c)) => {
                Some(a.iter().filter(|x| *x == c).cloned().collect())
            }
            (Some(Value::Array(a)), None) => Some(a.clone()),
            (_, Some(c)) => Some(vec![c.clone()]),
            _ => None,
        };
        let ty = if let Some(vals) = enum_vals {
            handled.extend(["enum", "const"]);
            let strs: Vec<String> = vals
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            if strs.len() == vals.iter().filter(|x| !x.is_null()).count() && !strs.is_empty() {
                if !types.is_empty() && !types.iter().any(|t| t == "string") {
                    self.unsupported(
                        ptr,
                        "type",
                        &obj["type"],
                        "the listed values do not have the declared type",
                    );
                }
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
                    let format = obj.get("format").and_then(|f| f.as_str());
                    let (mut min, mut max) = match format {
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
                    // JSON integers are unbounded; without int32/int64 or both bounds the
                    // modeled domain is the 64-bit range (CL-NFR-03: noted, never silent).
                    if format.is_none() && (min.is_none() || max.is_none()) {
                        self.schema.diagnostics.push(Diagnostic::warning(
                            "SCHEMA_NUMERIC_NARROWED",
                            ptr,
                            "integer without format or bounds is limited to the 64-bit range",
                        ));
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
                    // An x-scale beyond u32 is never truncated: it is out of the modeled range
                    // (opaque below, like any scale above 18).
                    let scale = obj
                        .get("x-scale")
                        .and_then(|x| x.as_u64())
                        .map(|x| u32::try_from(x).unwrap_or(u32::MAX))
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
                            let declared = obj.get("x-precision").map(|x| x.as_u64());
                            let precision = match declared {
                                Some(Some(p)) if p <= 18 => p as u32,
                                Some(Some(p)) if p > 18 => {
                                    self.schema.diagnostics.push(Diagnostic::warning(
                                        "SCHEMA_NUMERIC_NARROWED",
                                        ptr,
                                        format!(
                                            "x-precision {p} is narrowed to 18 digits: |x| < 10^{}",
                                            18 - s
                                        ),
                                    ));
                                    18
                                }
                                Some(_) => {
                                    let x = obj["x-precision"].clone();
                                    self.unsupported(
                                        ptr,
                                        "x-precision",
                                        &x,
                                        "x-precision must be a positive integer",
                                    );
                                    18
                                }
                                None => {
                                    self.schema.diagnostics.push(Diagnostic::warning(
                                        "DECIMAL_PRECISION_DEFAULT",
                                        ptr,
                                        format!(
                                            "no x-precision: precision defaulted to 18 digits, |x| < 10^{}",
                                            18 - s
                                        ),
                                    ));
                                    // A JSON number is unbounded: unless both declared bounds
                                    // fit the default precision, the domain is narrowed.
                                    let fits = |k: &str| {
                                        obj.get(k)
                                            .and_then(|x| parse_decimal(&x.to_string()).ok())
                                            .is_some_and(|(u, sc)| {
                                                // 10^n beyond i128 exceeds every parsed value.
                                                10i128.checked_pow(18 - s + sc).is_none_or(|p| {
                                                    u.unsigned_abs() < p.unsigned_abs()
                                                })
                                            })
                                    };
                                    if !(fits("minimum") && fits("maximum")) {
                                        self.schema.diagnostics.push(Diagnostic::warning(
                                            "SCHEMA_NUMERIC_NARROWED",
                                            ptr,
                                            format!(
                                                "number without x-precision or bounds within 18 digits is limited to |x| < 10^{}",
                                                18 - s
                                            ),
                                        ));
                                    }
                                    18
                                }
                            };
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
                            max_len: self.max_facet(obj, "maxLength", ptr),
                            pattern: self.pattern(obj, ptr),
                        }
                    } else {
                        match fmt {
                            Some("date-time") => Ty::timestamp(),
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
                                let pattern = self.pattern(obj, ptr);
                                let min_len = self.min_facet(obj, "minLength", ptr);
                                let max_len = self.max_facet(obj, "maxLength", ptr);
                                string_type(pattern, min_len, max_len)
                            }
                        }
                    }
                }
                Some("array") => {
                    handled.extend(["items", "minItems", "maxItems", "uniqueItems"]);
                    let item = match obj.get("items") {
                        Some(it) => {
                            let (t, n) = self.conv(it, &format!("{ptr}/items"), depth + 1);
                            if !matches!(t, Ty::Opaque { .. }) && self.null_state(it) == Null::Yes {
                                Ty::Nullable { of: Box::new(t) }
                            } else if n {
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
                        min_len: self.min_facet(obj, "minItems", ptr),
                        max_len: self.max_facet(obj, "maxItems", ptr),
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
                    if !obj.contains_key("type") {
                        self.schema.diagnostics.push(Diagnostic::warning(
                            contractlens_core::schema::TYPE_ASSUMED,
                            ptr,
                            "`properties` without `type` also accepts values that are not objects; they are not modeled (except null in a field or an item) and are refused at run time",
                        ));
                    }
                    let required: Vec<String> = obj
                        .get("required")
                        .and_then(|r| r.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    // Set lookups keep wide objects linear (CL-NFR-02).
                    let required_set: BTreeSet<&str> =
                        required.iter().map(String::as_str).collect();
                    let mut fields = vec![];
                    if let Some(Value::Object(props)) = obj.get("properties") {
                        for (k, pv) in props {
                            let pptr = format!("{ptr}/properties/{}", esc(k));
                            let (t, n) = self.conv(pv, &pptr, depth + 1);
                            // readOnly properties are absent from requests and writeOnly ones
                            // from responses: optional here (wider, sound for sources) and
                            // retained (target validity stays unknown).
                            let mut one_way = false;
                            for kw in ["readOnly", "writeOnly"] {
                                if let Some(x) = pv.get(kw).filter(|x| **x == Value::Bool(true)) {
                                    one_way = true;
                                    self.unsupported(
                                        &pptr,
                                        kw,
                                        x,
                                        "property is present in one direction only; modeled as optional",
                                    );
                                }
                            }
                            let mut f =
                                Field::new(k, t, required_set.contains(k.as_str()) && !one_way, n);
                            f.annotations = self.annotations(pv);
                            f.deprecated = pv.get("deprecated") == Some(&Value::Bool(true));
                            if let Some(d) = pv.get("default") {
                                f.default = Some(d.clone());
                            }
                            f.source = Some(SourceLoc {
                                line: self.span(&pptr).map(|s| s.line),
                                pointer: pptr,
                            });
                            fields.push(f);
                        }
                    }
                    let declared: BTreeSet<&str> = fields.iter().map(|f| f.name.as_str()).collect();
                    for r in &required {
                        if !declared.contains(r.as_str()) {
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
        ty
    }
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    openapi: bool,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    let contractlens_core::srcmap::Parsed { value: doc, spans } =
        contractlens_core::srcmap::parse(text, &opts.limits).map_err(|d| vec![d])?;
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
        dialect: if openapi {
            Dialect::of(&doc)
        } else {
            Dialect::JsonSchema
        },
        spans: contractlens_core::srcmap::Parsed {
            value: Value::Null,
            spans,
        },
        remote_stack: vec![],
        remote_docs: BTreeMap::new(),
        remote_entities: BTreeSet::new(),
        names: BTreeMap::new(),
        doc: &doc,
        union_stack: vec![],
        branch_cache: Default::default(),
    };
    // Name every definition before converting anything, so that references resolve to the
    // definition they point at even when two containers share a key.
    let containers: &[&str] = if openapi {
        &["components/schemas"]
    } else {
        &["$defs", "definitions"]
    };
    let mut defs: Vec<(String, String)> = vec![];
    for c in containers {
        if let Some(Value::Object(d)) = doc.pointer(&format!("/{c}")) {
            for k in d.keys() {
                let ptr = format!("/{c}/{}", esc(k));
                let n = ctx.fresh(k, &ptr);
                ctx.names.insert(format!("#{ptr}"), n.clone());
                defs.push((ptr, n));
            }
        }
    }
    for (ptr, n) in &defs {
        if let Some(v) = doc.pointer(ptr) {
            let (t, _) = ctx.conv(v, ptr, 0);
            ctx.null_record(v, &t, ptr);
            ctx.define(n.clone(), t, ptr);
        }
    }
    if openapi {
        if let Some(Value::Object(paths)) = doc.get("paths") {
            for (p, item) in paths {
                let item_ptr = format!("/paths/{}", esc(p));
                let Some((item, item_ptr)) = ctx.component(&doc, item, &item_ptr, "pathItems")
                else {
                    continue;
                };
                for method in METHODS {
                    let Some(op) = item.get(*method) else {
                        continue;
                    };
                    let opid = op
                        .get("operationId")
                        .and_then(|x| x.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| format!("{method}{}", p.replace(['/', '{', '}'], "_")));
                    let base = format!("{item_ptr}/{method}");
                    if let Some(rb) = op.get("requestBody")
                        && let Some((rb, rb_ptr)) =
                            ctx.component(&doc, rb, &format!("{base}/requestBody"), "requestBodies")
                    {
                        ctx.payloads(&rb, &rb_ptr, &format!("{opid}_request"));
                    }
                    if let Some(Value::Object(resps)) = op.get("responses") {
                        for (code, r) in resps {
                            let r_ptr = format!("{base}/responses/{}", esc(code));
                            if let Some((r, r_ptr)) = ctx.component(&doc, r, &r_ptr, "responses") {
                                ctx.payloads(&r, &r_ptr, &format!("{opid}_response_{code}"));
                            }
                        }
                    }
                }
            }
        }
    } else if doc.get("type").is_some()
        || doc.get("properties").is_some()
        || doc.get("$ref").is_some()
    {
        // A root that is only a local reference (with annotations) is the referenced definition.
        let pure_ref = doc.as_object().is_some_and(|o| {
            o.keys().all(|k| {
                k == "$ref"
                    || k == "$defs"
                    || k == "definitions"
                    || k.starts_with("x-")
                    || ANNOTATION_KEYWORDS.contains(&k.as_str())
            })
        });
        let target = doc
            .get("$ref")
            .and_then(|r| r.as_str())
            .and_then(|r| ctx.names.get(r))
            .cloned();
        match target {
            Some(t) if pure_ref => ctx.schema.root = Some(t),
            _ => {
                let title = doc
                    .get("title")
                    .and_then(|t| t.as_str())
                    .map(|s| s.replace(' ', ""))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Root".into());
                let root_name = ctx.fresh(&title, "");
                let (t, _) = ctx.conv(&doc, "", 0);
                ctx.null_record(&doc, &t, "");
                ctx.define(root_name.clone(), t, "");
                ctx.schema.root = Some(root_name);
            }
        }
    }
    if ctx.schema.entities.is_empty() {
        return Err(vec![Diagnostic::error(
            "SCHEMA_EMPTY",
            "",
            "no schema entities found",
        )]);
    }
    let mut diags = std::mem::take(&mut ctx.schema.diagnostics);
    for d in diags.iter_mut() {
        if d.span.is_none() {
            d.span = ctx.span(&d.path);
        }
    }
    ctx.schema.diagnostics = diags;
    Ok(ctx.schema)
}

impl Ctx<'_> {
    /// Follow local `$ref`s of an OpenAPI component object (`#/components/{kind}/Name`) up to
    /// the depth limit. A remote, dangling, cyclic or other reference is retained as unsupported.
    fn component(
        &mut self,
        doc: &Value,
        v: &Value,
        ptr: &str,
        kind: &str,
    ) -> Option<(Value, String)> {
        let prefix = format!("#/components/{kind}/");
        let mut cur = v.clone();
        let mut cur_ptr = ptr.to_string();
        for _ in 0..=self.opts.limits.max_depth {
            let Some(r) = cur.get("$ref").and_then(|r| r.as_str()).map(String::from) else {
                return Some((cur, cur_ptr));
            };
            let target = r
                .strip_prefix(&prefix)
                .filter(|n| !n.contains('/'))
                .and_then(|_| doc.pointer(&r[1..]));
            match target {
                Some(t) => {
                    cur = t.clone();
                    cur_ptr = r[1..].to_string();
                }
                None => {
                    self.unsupported(
                        &cur_ptr,
                        "$ref",
                        &Value::String(r),
                        &format!("reference does not resolve to a local components/{kind} entry; its payloads are not modeled"),
                    );
                    return None;
                }
            }
        }
        self.unsupported(
            ptr,
            "$ref",
            v.get("$ref").unwrap_or(&Value::Null),
            "reference chain exceeds the depth limit (cyclic?); its payloads are not modeled",
        );
        None
    }

    /// Entities for the JSON payloads of a request body or response object. A payload that is a
    /// reference to a named schema is that schema; other media types are retained.
    fn payloads(&mut self, obj: &Value, ptr: &str, base_name: &str) {
        let Some(Value::Object(content)) = obj.get("content") else {
            return;
        };
        for (mt, m) in content {
            let mptr = format!("{ptr}/content/{}", esc(mt));
            if !is_json_media_type(mt) {
                self.unsupported(
                    &mptr,
                    "content",
                    &Value::String(mt.clone()),
                    "payload media type is not JSON; its schema is not modeled",
                );
                continue;
            }
            let Some(sch) = m.get("schema") else {
                continue;
            };
            if sch.get("$ref").is_some() {
                continue;
            }
            let sptr = format!("{mptr}/schema");
            let n = self.fresh(base_name, &sptr);
            let (t, _) = self.conv(sch, &sptr, 0);
            self.null_record(sch, &t, &sptr);
            self.define(n, t, &sptr);
        }
    }
}
