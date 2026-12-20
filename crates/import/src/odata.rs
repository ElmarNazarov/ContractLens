//! OData v3/v4 CSDL `$metadata` subset (CL-FR-06). The document is supplied by the caller
//! (never fetched). DTDs/entities are rejected. Entity, complex and enum types are modeled;
//! navigation properties, unknown EDM types, v4 collections with nullable items and every
//! annotation term other than documentation-only Core terms are retained as unsupported. Term
//! aliases declared by `edmx:Include` or `Schema` are resolved to their vocabulary namespace.
use crate::ImportOptions;
use contractlens_core::diag::Diagnostic;
use contractlens_core::schema::{Field, OpaqueConstraint, SchemaIr, SourceLoc, Ty};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::BTreeMap;

/// Terms that only document or present a model element and never constrain its values.
const DOCUMENTATION_TERMS: &[&str] = &[
    "Org.OData.Core.V1.Description",
    "Org.OData.Core.V1.LongDescription",
    "com.sap.vocabularies.Common.v1.Label",
    "com.sap.vocabularies.Common.v1.Heading",
    "com.sap.vocabularies.Common.v1.QuickInfo",
];

/// Vocabularies about presentation or service capabilities (what a client may display, or
/// which query options a service supports): their terms do not restrict values.
const NON_CONSTRAINING_VOCABULARIES: &[&str] =
    &["com.sap.vocabularies.UI.v1.", "Org.OData.Capabilities.V1."];

fn constrains_values(term: &str) -> bool {
    !DOCUMENTATION_TERMS.contains(&term)
        && !NON_CONSTRAINING_VOCABULARIES
            .iter()
            .any(|ns| term.starts_with(ns))
}

/// Resolve the alias of a qualified term name (`Alias.Term`) to its namespace.
fn resolve_term(term: &str, aliases: &BTreeMap<String, String>) -> String {
    match term.rsplit_once('.') {
        Some((prefix, local)) => match aliases.get(prefix) {
            Some(ns) => format!("{ns}.{local}"),
            None => term.to_string(),
        },
        None => term.to_string(),
    }
}

fn attrs(e: &BytesStart) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for a in e.attributes().flatten() {
        let k = a.key.local_name().as_ref().to_string();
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

fn edm_type(t: &str, a: &BTreeMap<String, String>, enums: &[String], complex: &[String]) -> Ty {
    if let Some(inner) = t
        .strip_prefix("Collection(")
        .and_then(|x| x.strip_suffix(')'))
    {
        // Facets (MaxLength, Precision, Scale) on a collection property apply to its items.
        return Ty::Vector {
            item: Box::new(edm_type(inner, a, enums, complex)),
            min_len: 0,
            max_len: None,
            unique: false,
        };
    }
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
        "Edm.DateTimeOffset" => Ty::timestamp(),
        "Edm.Date" => Ty::Date,
        "Edm.DateTime" => Ty::Opaque {
            reason: "Edm.DateTime (v3) has no offset; culture/time zone unknown".into(),
        },
        "Edm.Guid" => Ty::Identifier {
            namespace: "guid".into(),
            max_len: Some(36),
            pattern: None,
        },
        other => {
            let short = other.rsplit('.').next().unwrap_or(other);
            if enums.iter().any(|e| e == short) || complex.iter().any(|e| e == short) {
                Ty::Ref {
                    name: short.to_string(),
                }
            } else {
                Ty::Opaque {
                    reason: format!("EDM type {other} not modeled"),
                }
            }
        }
    }
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    // Pass 1: collect type names so references resolve regardless of declaration order.
    let mut enums: Vec<String> = vec![];
    let mut complex: Vec<String> = vec![];
    let mut version = String::new();
    // Namespace aliases from edmx:Include and Schema, for resolving annotation terms.
    let mut aliases: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut r = Reader::from_str(text);
        let mut nodes = 0usize;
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
                        "EnumType" => enums.extend(a.get("Name").cloned()),
                        "EntityType" | "ComplexType" => complex.extend(a.get("Name").cloned()),
                        "Include" | "Schema" => {
                            if let (Some(ns), Some(al)) = (a.get("Namespace"), a.get("Alias")) {
                                aliases.insert(al.clone(), ns.clone());
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => return Err(vec![Diagnostic::error("XML_SYNTAX", "", e.to_string())]),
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
    let mut r = Reader::from_str(text);
    let mut cur: Option<(String, Vec<Field>, bool)> = None; // (name, fields, is_entity)
    let mut cur_enum: Option<(String, Vec<String>)> = None;
    let mut keys: Vec<String> = vec![];
    let mut in_key = false;
    let v4 = version.starts_with('4');
    // Annotation context: the property being read, or the target of an <Annotations> block.
    let mut cur_prop: Option<String> = None;
    let mut cur_target: Option<String> = None;
    loop {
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
                    "Key" => in_key = false,
                    "Property" => cur_prop = None,
                    "Annotations" => cur_target = None,
                    _ => {}
                }
                continue;
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(vec![Diagnostic::error("XML_SYNTAX", "", e.to_string())]),
            _ => continue,
        };
        let Some(e) = e else { continue };
        let a = attrs(&e);
        match e.local_name().as_ref() {
            "EntityType" | "ComplexType" => {
                if !empty {
                    cur = Some((
                        a.get("Name").cloned().unwrap_or_default(),
                        vec![],
                        e.local_name().as_ref() == "EntityType",
                    ));
                }
                if a.contains_key("BaseType") {
                    s.unsupported.push(OpaqueConstraint {
                        path: a.get("Name").cloned().unwrap_or_default(),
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
                    let mut ty = edm_type(tstr, &a, &enums, &complex);
                    let mut nullable = a.get("Nullable").map(|v| v != "false").unwrap_or(true);
                    let required = !nullable;
                    if v4 && tstr.starts_with("Collection(") {
                        // v4: Nullable applies to the items; a collection itself is never null.
                        if nullable {
                            s.unsupported.push(OpaqueConstraint {
                                path: format!("{tn}/{pname}"),
                                keyword: "Nullable".into(),
                                value: serde_json::Value::Bool(true),
                                reason: "nullable collection items are not modeled".into(),
                            });
                            ty = Ty::Opaque {
                                reason: "collection with nullable items".into(),
                            };
                        }
                        nullable = false;
                    }
                    if !empty {
                        cur_prop = Some(format!("{tn}/{pname}"));
                    }
                    let mut f = Field::new(&pname, ty, required, nullable);
                    f.source = Some(SourceLoc {
                        pointer: format!("{tn}/{pname}"),
                        line: None,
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
                cur_enum = Some((a.get("Name").cloned().unwrap_or_default(), vec![]));
                if a.get("IsFlags").map(|v| v == "true").unwrap_or(false) {
                    s.unsupported.push(OpaqueConstraint {
                        path: a.get("Name").cloned().unwrap_or_default(),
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
                let term = resolve_term(a.get("Term").map(|t| t.as_str()).unwrap_or(""), &aliases);
                // No annotation term is modeled: Validation terms constrain values, and terms
                // of other or unknown vocabularies may too. Only documentation, presentation
                // and capability terms are ignored.
                if constrains_values(&term) {
                    let path = cur_prop
                        .clone()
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
            "Member" => {
                if let Some((_, v)) = cur_enum.as_mut() {
                    v.extend(a.get("Name").cloned());
                }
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
    Ok(crate::finish(s))
}
