//! OData v3/v4 CSDL `$metadata` subset (CL-FR-06). The document is supplied by the caller
//! (never fetched). DTDs/entities are rejected. Entity, complex and enum types are modeled;
//! navigation properties, unknown EDM types, value restricting facets that are not modeled
//! (`Unicode="false"`, `FixedLength="true"`, a `DateTimeOffset` `Precision` above 9) and every
//! annotation term other than documentation-only Core terms are retained as unsupported. A v4
//! collection has nullable items when it declares `Nullable="true"`; without the attribute, or
//! when the item type is opaque or recursive, it is retained as unsupported. `Core.Revisions`
//! marks deprecated properties and enum members. Term aliases declared by `edmx:Include` or
//! `Schema` are resolved to their vocabulary namespace.
//!
//! Types are identified by namespace: a type keeps its short name as entity name when no other
//! namespace declares the same name, otherwise it is named `Namespace_Name` (dots replaced by
//! `_`), and type references resolve through the namespace or its alias.
use crate::ImportOptions;
use contractlens_core::diag::{Diagnostic, Span};
use contractlens_core::schema::{Field, OpaqueConstraint, SchemaIr, SourceLoc, Ty};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::{BTreeMap, BTreeSet};

/// Terms that only document or present a model element and never constrain its values.
const DOCUMENTATION_TERMS: &[&str] = &[
    "Org.OData.Core.V1.Description",
    "Org.OData.Core.V1.LongDescription",
    "com.sap.vocabularies.Common.v1.Label",
    "com.sap.vocabularies.Common.v1.Heading",
    "com.sap.vocabularies.Common.v1.QuickInfo",
];

/// Revision history of a model element; modeled as deprecation, never a value constraint.
const REVISIONS_TERM: &str = "Org.OData.Core.V1.Revisions";

/// Vocabularies about presentation or service capabilities (what a client may display, or
/// which query options a service supports): their terms do not restrict values.
const NON_CONSTRAINING_VOCABULARIES: &[&str] =
    &["com.sap.vocabularies.UI.v1.", "Org.OData.Capabilities.V1."];

fn constrains_values(term: &str) -> bool {
    !DOCUMENTATION_TERMS.contains(&term)
        && term != REVISIONS_TERM
        && !NON_CONSTRAINING_VOCABULARIES
            .iter()
            .any(|ns| term.starts_with(ns))
}

/// Resolve the alias of a qualified name (`Alias.Name`) to its namespace.
fn resolve_alias(term: &str, aliases: &BTreeMap<String, String>) -> String {
    match term.rsplit_once('.') {
        Some((prefix, local)) => match aliases.get(prefix) {
            Some(ns) => format!("{ns}.{local}"),
            None => term.to_string(),
        },
        None => term.to_string(),
    }
}

/// Attributes by qualified name: EDM attributes are unprefixed, so a vendor attribute such as
/// `sap:label` can never be mistaken for an EDM facet.
fn attrs(e: &BytesStart) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for a in e.attributes().flatten() {
        let k = a.key.as_ref().to_string();
        let v = a
            .value
            .to_string()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        m.insert(k, v);
    }
    m
}

/// Modeled types by qualified name (`Namespace.Name`), with their entity names.
struct Types {
    entity_names: BTreeMap<String, String>,
    aliases: BTreeMap<String, String>,
}

impl Types {
    /// Entity name of a qualified type reference (namespace or alias qualified).
    fn entity(&self, qualified: &str) -> Option<&String> {
        self.entity_names.get(qualified).or_else(|| {
            self.entity_names
                .get(&resolve_alias(qualified, &self.aliases))
        })
    }
}

/// Most fraction-of-second digits of a timestamp profile (OData allows up to 12).
const MAX_TS_DIGITS: u32 = 9;

/// Reason of a collection whose items may be null but are not modeled as such.
const NULLABLE_ITEMS: &str = "collection with nullable items";

fn nullable_items(path: String) -> OpaqueConstraint {
    OpaqueConstraint {
        path,
        keyword: "Nullable".into(),
        value: serde_json::Value::Bool(true),
        reason: "nullable collection items are not modeled".into(),
    }
}

/// The canonical type of an EDM type string. `Collection(...)` nesting is unwrapped iteratively
/// and bounded by the depth limit (CL-NFR-02).
fn edm_type(
    t: &str,
    a: &BTreeMap<String, String>,
    types: &Types,
    max_depth: usize,
) -> Result<Ty, Diagnostic> {
    let mut inner = t;
    let mut levels = 0usize;
    while let Some(x) = inner
        .strip_prefix("Collection(")
        .and_then(|x| x.strip_suffix(')'))
    {
        inner = x;
        levels += 1;
        if levels > max_depth {
            return Err(Diagnostic::error(
                "LIMIT_DEPTH",
                "",
                format!("Collection nesting exceeds the depth limit {max_depth}"),
            ));
        }
    }
    // Facets (MaxLength, Precision, Scale) on a collection property apply to its items.
    let mut ty = scalar_type(inner, a, types);
    for _ in 0..levels {
        ty = Ty::Vector {
            item: Box::new(ty),
            min_len: 0,
            max_len: None,
            unique: false,
        };
    }
    Ok(ty)
}

fn scalar_type(t: &str, a: &BTreeMap<String, String>, types: &Types) -> Ty {
    let num = |k: &str| a.get(k).and_then(|x| x.parse::<u32>().ok());
    match t {
        "Edm.String" => Ty::String {
            min_len: 0,
            max_len: num("MaxLength"),
            pattern: None,
            format: None,
            charset: None,
        },
        "Edm.Boolean" => Ty::Bool,
        "Edm.Byte" => Ty::Int {
            min: Some(0),
            max: Some(255),
        },
        "Edm.SByte" => Ty::Int {
            min: Some(-128),
            max: Some(127),
        },
        "Edm.Int16" => Ty::Int {
            min: Some(i16::MIN as i64),
            max: Some(i16::MAX as i64),
        },
        "Edm.Int32" => Ty::Int {
            min: Some(i32::MIN as i64),
            max: Some(i32::MAX as i64),
        },
        "Edm.Int64" => Ty::int(),
        "Edm.Decimal" => match (num("Precision"), a.get("Scale").map(|s| s.as_str())) {
            (Some(p), Some(s)) if p <= 18 && s.parse::<u32>().is_ok() => Ty::Decimal {
                precision: p,
                scale: s.parse().unwrap_or(0),
                min: None,
                max: None,
                max_fraction_digits: None,
            },
            (Some(p), None) if p <= 18 => Ty::Decimal {
                precision: p,
                scale: 0,
                min: None,
                max: None,
                max_fraction_digits: None,
            },
            _ => Ty::Opaque {
                reason:
                    "Edm.Decimal without Precision ≤ 18 and numeric Scale (variable/floating scale)"
                        .into(),
            },
        },
        "Edm.Double" | "Edm.Single" => Ty::Opaque {
            reason: format!("{t} is binary floating point"),
        },
        "Edm.DateTimeOffset" => Ty::Timestamp {
            precision: num("Precision").filter(|p| *p <= MAX_TS_DIGITS),
            offset: Default::default(),
        },
        "Edm.Date" => Ty::Date,
        "Edm.DateTime" => Ty::Opaque {
            reason: "Edm.DateTime (v3) has no offset; culture/time zone unknown".into(),
        },
        "Edm.Guid" => Ty::Identifier {
            namespace: "guid".into(),
            max_len: Some(36),
            pattern: None,
        },
        other => match types.entity(other) {
            Some(n) => Ty::Ref { name: n.clone() },
            None => Ty::Opaque {
                reason: format!("EDM type {other} not modeled"),
            },
        },
    }
}

/// Facets that restrict the values of a modeled property but are not part of its canonical
/// type: (attribute, reason). `item` is the type string without `Collection(...)`.
fn unmodeled_facets(item: &str, a: &BTreeMap<String, String>) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![];
    if item == "Edm.String" {
        if a.get("Unicode").is_some_and(|v| v == "false") {
            out.push((
                "Unicode",
                "ASCII-only strings (Unicode=\"false\") are not modeled",
            ));
        }
        if a.get("FixedLength").is_some_and(|v| v == "true") {
            out.push(("FixedLength", "fixed-length strings are not modeled"));
        }
    }
    if item == "Edm.DateTimeOffset"
        && a.get("Precision")
            .is_some_and(|p| p.parse::<u32>().map_or(true, |p| p > MAX_TS_DIGITS))
    {
        out.push((
            "Precision",
            "fractional-second precision above 9 digits is not modeled",
        ));
    }
    out
}

fn collection_item(t: &str) -> &str {
    let mut inner = t;
    while let Some(x) = inner
        .strip_prefix("Collection(")
        .and_then(|x| x.strip_suffix(')'))
    {
        inner = x;
    }
    inner
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    let starts = crate::line_starts(text);
    let span_at = |pos: u64| Span {
        line: crate::line_of(&starts, pos as usize),
        col: 1,
    };
    let xml_err = |r: &Reader<&[u8]>, e: quick_xml::Error| {
        let mut d = Diagnostic::error("XML_SYNTAX", "", e.to_string());
        d.span = Some(span_at(r.error_position()));
        vec![d]
    };
    // Pass 1: collect qualified type names so references resolve regardless of declaration
    // order, and namespace aliases (for type references and annotation terms).
    let mut declared: Vec<(String, String)> = vec![]; // (namespace, name)
    let mut version = String::new();
    let mut aliases: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut r = Reader::from_str(text);
        let mut nodes = 0usize;
        let mut ns = String::new();
        loop {
            match r.read_event() {
                Ok(Event::DocType(_)) => {
                    return Err(vec![Diagnostic::error(
                        "XML_DTD",
                        "",
                        "DTD declarations are not allowed (entity expansion risk)",
                    )]);
                }
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                    nodes += 1;
                    if nodes > opts.limits.max_nodes {
                        return Err(vec![Diagnostic::error(
                            "LIMIT_NODES",
                            "",
                            "metadata exceeds node limit",
                        )]);
                    }
                    let a = attrs(&e);
                    match e.local_name().as_ref() {
                        "Edmx" => version = a.get("Version").cloned().unwrap_or_default(),
                        "EnumType" | "EntityType" | "ComplexType" => {
                            if let Some(n) = a.get("Name") {
                                declared.push((ns.clone(), n.clone()));
                            }
                        }
                        "Schema" => {
                            ns = a.get("Namespace").cloned().unwrap_or_default();
                            if let (Some(n), Some(al)) = (a.get("Namespace"), a.get("Alias")) {
                                aliases.insert(al.clone(), n.clone());
                            }
                        }
                        "Include" => {
                            if let (Some(n), Some(al)) = (a.get("Namespace"), a.get("Alias")) {
                                aliases.insert(al.clone(), n.clone());
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::End(e)) if e.local_name().as_ref() == "Schema" => ns.clear(),
                Ok(Event::Eof) => break,
                Err(e) => return Err(xml_err(&r, e)),
                _ => {}
            }
        }
    }
    if !(version.starts_with('4') || version.starts_with('1') || version.starts_with('3')) {
        return Err(vec![Diagnostic::error(
            "ODATA_VERSION",
            "/Edmx",
            format!("unsupported or missing edmx Version '{version}'"),
        )]);
    }
    let mut s = SchemaIr::new(name, "odata", &version, digest.to_string());
    // Entity names: the short name when unique across namespaces, else `Namespace_Name`.
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, n) in &declared {
        *count.entry(n.as_str()).or_default() += 1;
    }
    let mut entity_names: BTreeMap<String, String> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for (_, n) in &declared {
        if count[n.as_str()] == 1 {
            taken.insert(n.clone());
        }
    }
    for (ns, n) in &declared {
        let full = format!("{ns}.{n}");
        if entity_names.contains_key(&full) {
            return Err(vec![Diagnostic::error(
                "ODATA_DUPLICATE_TYPE",
                full.clone(),
                format!("type '{full}' is declared more than once"),
            )]);
        }
        let ename = if count[n.as_str()] == 1 {
            n.clone()
        } else {
            let base = format!("{}_{n}", ns.replace('.', "_"));
            let e = crate::fresh_name(&base, &|x: &str| taken.contains(x));
            taken.insert(e.clone());
            s.diagnostics.push(Diagnostic::warning(
                "SCHEMA_NAME_COLLISION",
                full.clone(),
                format!(
                    "type name '{n}' is declared in several namespaces; '{full}' is entity '{e}'"
                ),
            ));
            e
        };
        entity_names.insert(full, ename);
    }
    let types = Types {
        entity_names,
        aliases,
    };
    let entity_of = |ns: &str, n: &str| {
        types
            .entity_names
            .get(&format!("{ns}.{n}"))
            .cloned()
            .unwrap_or_else(|| n.to_string())
    };
    // Resolve an annotation target `Namespace.Type/Member` to (entity, member).
    let target_member = |t: &str| -> Option<(String, String)> {
        let (ty, member) = t.split_once('/')?;
        Some((types.entity(ty)?.clone(), member.to_string()))
    };

    let mut r = Reader::from_str(text);
    let mut ns = String::new();
    let mut cur: Option<(String, Vec<Field>, bool)> = None; // (entity name, fields, is_entity)
    let mut cur_enum: Option<(String, Vec<String>)> = None;
    let mut cur_member: Option<(String, String)> = None; // (enum entity, member)
    let mut keys: Vec<String> = vec![];
    let mut in_key = false;
    let v4 = version.starts_with('4');
    // Annotation context: the property being read, or the target of an <Annotations> block.
    let mut cur_prop: Option<(String, String)> = None; // (entity, property)
    let mut cur_target: Option<String> = None;
    // Inside a Core.Revisions annotation: the (entity, member) it is about.
    let mut revisions: Option<Option<(String, String)>> = None;
    // (entity, field or enum member) declared deprecated.
    let mut deprecated: BTreeSet<(String, String)> = BTreeSet::new();
    loop {
        let pos = r.buffer_position();
        let ev = r.read_event();
        let (e, empty) = match ev {
            Ok(Event::Start(e)) => (Some(e), false),
            Ok(Event::Empty(e)) => (Some(e), true),
            Ok(Event::End(e)) => {
                match e.local_name().as_ref() {
                    "EntityType" | "ComplexType" => {
                        if let Some((n, mut fields, _)) = cur.take() {
                            for f in fields.iter_mut() {
                                if keys.contains(&f.name) {
                                    f.annotations.identity = true;
                                    f.nullable = false;
                                }
                            }
                            keys.clear();
                            s.entities.insert(
                                n,
                                Ty::Record {
                                    fields,
                                    closed: false,
                                },
                            );
                        }
                    }
                    "EnumType" => {
                        if let Some((n, mut v)) = cur_enum.take() {
                            v.sort();
                            s.entities.insert(n, Ty::Enum { values: v });
                        }
                    }
                    "Schema" => ns.clear(),
                    "Key" => in_key = false,
                    "Property" => cur_prop = None,
                    "Member" => cur_member = None,
                    "Annotations" => cur_target = None,
                    "Annotation" => revisions = None,
                    _ => {}
                }
                continue;
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(xml_err(&r, e)),
            _ => continue,
        };
        let Some(e) = e else { continue };
        let a = attrs(&e);
        let line = span_at(pos).line;
        match e.local_name().as_ref() {
            "Schema" => ns = a.get("Namespace").cloned().unwrap_or_default(),
            "EntityType" | "ComplexType" => {
                let tname = entity_of(&ns, a.get("Name").map(|x| x.as_str()).unwrap_or(""));
                if !empty {
                    cur = Some((
                        tname.clone(),
                        vec![],
                        e.local_name().as_ref() == "EntityType",
                    ));
                }
                if a.contains_key("BaseType") {
                    s.unsupported.push(OpaqueConstraint {
                        path: tname,
                        keyword: "BaseType".into(),
                        value: serde_json::Value::String(a["BaseType"].clone()),
                        reason: "type inheritance not modeled".into(),
                    });
                }
            }
            "Key" => in_key = true,
            "PropertyRef" if in_key => keys.extend(a.get("Name").cloned()),
            "Property" => {
                if let Some((tn, fields, _)) = cur.as_mut() {
                    let pname = a.get("Name").cloned().unwrap_or_default();
                    let tstr = a.get("Type").map(|s| s.as_str()).unwrap_or("");
                    let mut ty =
                        edm_type(tstr, &a, &types, opts.limits.max_depth).map_err(|mut d| {
                            d.path = format!("{tn}/{pname}");
                            d.span = Some(Span { line, col: 1 });
                            vec![d]
                        })?;
                    for (facet, reason) in unmodeled_facets(collection_item(tstr), &a) {
                        s.unsupported.push(OpaqueConstraint {
                            path: format!("{tn}/{pname}"),
                            keyword: facet.into(),
                            value: serde_json::Value::String(a[facet].clone()),
                            reason: reason.into(),
                        });
                    }
                    let mut nullable = a.get("Nullable").map(|v| v != "false").unwrap_or(true);
                    let required = !nullable;
                    if v4 && tstr.starts_with("Collection(") {
                        // v4: Nullable applies to the items; a collection itself is never null.
                        // Without the attribute a client cannot assume a default for the items.
                        let declared = a.get("Nullable").is_some_and(|v| v == "true");
                        ty = match ty {
                            Ty::Vector {
                                item,
                                min_len,
                                max_len,
                                unique,
                            } if declared
                                && !matches!(*item, Ty::Opaque { .. } | Ty::Vector { .. }) =>
                            {
                                Ty::Vector {
                                    item: Box::new(Ty::Nullable { of: item }),
                                    min_len,
                                    max_len,
                                    unique,
                                }
                            }
                            _ if nullable => {
                                s.unsupported.push(nullable_items(format!("{tn}/{pname}")));
                                Ty::Opaque {
                                    reason: NULLABLE_ITEMS.into(),
                                }
                            }
                            t => t,
                        };
                        nullable = false;
                    }
                    if !empty {
                        cur_prop = Some((tn.clone(), pname.clone()));
                    }
                    let mut f = Field::new(&pname, ty, required, nullable);
                    f.source = Some(SourceLoc {
                        pointer: format!("{tn}/{pname}"),
                        line: Some(line),
                    });
                    if a.contains_key("DefaultValue") {
                        f.default = a
                            .get("DefaultValue")
                            .map(|d| serde_json::Value::String(d.clone()));
                    }
                    fields.push(f);
                }
            }
            "NavigationProperty" => {
                let path = format!(
                    "{}/{}",
                    cur.as_ref().map(|c| c.0.as_str()).unwrap_or(""),
                    a.get("Name").cloned().unwrap_or_default()
                );
                s.unsupported.push(OpaqueConstraint {
                    path,
                    keyword: "NavigationProperty".into(),
                    value: serde_json::Value::Null,
                    reason:
                        "navigation properties (relationships) are not part of the payload shape"
                            .into(),
                });
            }
            "EnumType" if !empty => {
                let ename = entity_of(&ns, a.get("Name").map(|x| x.as_str()).unwrap_or(""));
                cur_enum = Some((ename.clone(), vec![]));
                if a.get("IsFlags").map(|v| v == "true").unwrap_or(false) {
                    s.unsupported.push(OpaqueConstraint {
                        path: ename,
                        keyword: "IsFlags".into(),
                        value: serde_json::Value::Bool(true),
                        reason: "flag enums are not modeled".into(),
                    });
                }
            }
            "Annotations" if !empty => {
                cur_target = a.get("Target").cloned();
            }
            "Annotation" => {
                let term = resolve_alias(
                    a.get("Term").map(|t| t.as_str()).unwrap_or(""),
                    &types.aliases,
                );
                if term == REVISIONS_TERM {
                    if !empty {
                        let about = cur_prop
                            .clone()
                            .or_else(|| cur_member.clone())
                            .or_else(|| cur_target.as_deref().and_then(target_member));
                        revisions = Some(about);
                    }
                } else if constrains_values(&term) {
                    // No other annotation term is modeled: Validation terms constrain values,
                    // and terms of other or unknown vocabularies may too. Only documentation,
                    // presentation and capability terms are ignored.
                    let path = cur_prop
                        .as_ref()
                        .map(|(t, p)| format!("{t}/{p}"))
                        .or_else(|| cur_target.clone())
                        .or_else(|| cur.as_ref().map(|c| c.0.clone()))
                        .unwrap_or_default();
                    let value: serde_json::Map<String, serde_json::Value> = a
                        .iter()
                        .filter(|(k, _)| k.as_str() != "Term")
                        .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                        .collect();
                    let reason = if term.contains("Validation.") {
                        "validation annotation not modeled"
                    } else {
                        "annotation term not modeled"
                    };
                    s.unsupported.push(OpaqueConstraint {
                        path,
                        keyword: term,
                        value: serde_json::Value::Object(value),
                        reason: reason.into(),
                    });
                }
            }
            "PropertyValue" | "EnumMember" => {
                // Core.Revisions: a revision of kind Deprecated or Retired.
                if let Some(Some(about)) = &revisions {
                    let kind_deprecated = a.get("Property").is_some_and(|p| p == "Kind")
                        && a.get("EnumMember")
                            .is_some_and(|m| m.ends_with("/Deprecated") || m.ends_with("/Retired"));
                    if kind_deprecated {
                        deprecated.insert(about.clone());
                    }
                }
            }
            "Member" => {
                if let Some((en, v)) = cur_enum.as_mut()
                    && let Some(m) = a.get("Name")
                {
                    v.push(m.clone());
                    if !empty {
                        cur_member = Some((en.clone(), m.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    for (ent, member) in deprecated {
        match s.entities.get_mut(&ent) {
            Some(Ty::Record { fields, .. }) => {
                if let Some(f) = fields.iter_mut().find(|f| f.name == member) {
                    f.deprecated = true;
                }
            }
            Some(Ty::Enum { values }) if values.contains(&member) => {
                let d = s.deprecated_values.entry(ent).or_default();
                d.push(member);
                d.sort();
                d.dedup();
            }
            _ => {}
        }
    }
    if s.entities.is_empty() {
        return Err(vec![Diagnostic::error(
            "SCHEMA_EMPTY",
            "",
            "no EntityType/ComplexType/EnumType found",
        )]);
    }
    for (entity, field) in crate::keep_unreadable_lists_opaque(&mut s, NULLABLE_ITEMS) {
        s.unsupported
            .push(nullable_items(format!("{entity}/{field}")));
    }
    Ok(s)
}
