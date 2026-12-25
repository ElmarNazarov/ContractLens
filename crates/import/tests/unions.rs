//! Tagged unions and regex patterns at import (CL-FR-03, CL-FR-04, CL-FR-07, CL-FR-26,
//! CL-T-04): a union becomes a type only when its tag is unambiguous, and a pattern only when it
//! is in the certified subset; everything else is retained as unsupported, never dropped.
use contractlens_core::schema::{SchemaIr, Ty};
use contractlens_core::value::from_json_typed;
use contractlens_import::drift::{self, Impact};
use contractlens_import::{Format, ImportOptions, import};
use serde_json::{Value as J, json};

fn load(text: &str, f: Format) -> SchemaIr {
    import("s", text, f, &ImportOptions::new()).unwrap_or_else(|d| panic!("{text}: {d:?}"))
}

fn field(s: &SchemaIr, entity: &str, name: &str) -> (Ty, bool) {
    let t = s.resolve_entity(Some(entity)).unwrap();
    let f = t.field_at(&[name.to_string()]).expect(name);
    (f.ty.clone(), f.nullable)
}

fn tags(t: &Ty) -> (String, Vec<String>) {
    let Ty::TaggedUnion {
        discriminator,
        cases,
    } = t
    else {
        panic!("not a tagged union: {t:?}");
    };
    (
        discriminator.clone(),
        cases.iter().map(|c| c.tag.clone()).collect(),
    )
}

/// JSON Schema document with one property `u` and the definitions `defs`.
fn doc(u: J, defs: J) -> String {
    json!({"title": "R", "type": "object", "properties": {"u": u}, "$defs": defs}).to_string()
}

fn obj(props: J, required: &[&str]) -> J {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn refs() -> J {
    json!({"oneOf": [{"$ref": "#/$defs/Card"}, {"$ref": "#/$defs/Cash"}]})
}

fn defs() -> J {
    json!({
        "Card": obj(json!({"kind": {"const": "card"}, "last4": {"type": "string"}}), &["kind", "last4"]),
        "Cash": obj(json!({"kind": {"enum": ["cash", "coins"]}, "fee": {"type": "integer"}}), &["kind"]),
    })
}

/// The union was kept opaque, recorded as unsupported and diagnosed with `why`.
fn assert_opaque(s: &SchemaIr, entity: &str, why: &str) {
    assert!(
        matches!(field(s, entity, "u").0, Ty::Opaque { .. }),
        "{:?}",
        field(s, entity, "u")
    );
    assert!(
        s.unsupported
            .iter()
            .any(|u| u.keyword == "oneOf" || u.keyword == "anyOf"),
        "{:?}",
        s.unsupported
    );
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "UNION_NOT_TAGGED" && d.message.contains(why)),
        "{why}: {:?}",
        s.diagnostics
    );
}

#[test]
fn a_one_of_with_distinct_constant_tags_is_a_tagged_union() {
    let s = load(&doc(refs(), defs()), Format::JsonSchema);
    assert!(s.unsupported.is_empty(), "{:?}", s.unsupported);
    let (t, nullable) = field(&s, "R", "u");
    assert_eq!(
        tags(&t),
        (
            "kind".into(),
            vec!["card".into(), "cash".into(), "coins".into()]
        )
    );
    assert!(!nullable);
    for good in [
        json!({"kind": "card", "last4": "1"}),
        json!({"kind": "coins", "fee": 1}),
        json!({"kind": "cash"}),
    ] {
        assert!(from_json_typed(&good, &t, "").is_ok(), "{good}");
    }
    for bad in [
        json!({"kind": "card"}),
        json!({"kind": "wire"}),
        json!({"kind": "cash", "last4": "1"}),
    ] {
        assert!(from_json_typed(&bad, &t, "").is_err(), "{bad}");
    }
    // anyOf means the same for mutually exclusive branches; a null branch makes it nullable.
    let mut any = json!({"anyOf": refs()["oneOf"].clone()});
    any["anyOf"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": "null"}));
    let (t2, nullable) = field(&load(&doc(any, defs()), Format::JsonSchema), "R", "u");
    assert_eq!(t2, t);
    assert!(nullable);
    // Keywords next to the union are retained.
    let mut side = refs();
    side["minProperties"] = json!(1);
    let s = load(&doc(side, defs()), Format::JsonSchema);
    assert!(
        s.unsupported.iter().any(|u| u.keyword == "minProperties"),
        "{:?}",
        s.unsupported
    );
}

#[test]
fn constraints_inside_the_branches_are_retained() {
    let inline = json!({"oneOf": [
        obj(json!({"kind": {"const": "a"}, "x": {"type": "string", "pattern": "(?=a)b"}}), &["kind"]),
        obj(json!({"kind": {"const": "b"}}), &["kind"]),
    ]});
    let s = load(&doc(inline, json!({})), Format::JsonSchema);
    assert_eq!(tags(&field(&s, "R", "u").0).1, ["a", "b"]);
    assert!(s.unsupported.iter().any(|u| u.keyword == "pattern"));
    let mut d = defs();
    d["Card"]["minProperties"] = json!(2);
    let s = load(&doc(refs(), d), Format::JsonSchema);
    assert_eq!(
        s.unsupported
            .iter()
            .filter(|u| u.keyword == "minProperties")
            .count(),
        1,
        "{:?}",
        s.unsupported
    );
}

#[test]
fn ambiguous_unions_stay_opaque_with_a_diagnostic() {
    let with = |edit: &dyn Fn(&mut J)| {
        let mut d = defs();
        edit(&mut d);
        load(&doc(refs(), d), Format::JsonSchema)
    };
    for (s, why) in [
        // The tag is optional, shared by two branches, not constant, or absent.
        (
            with(&|d| d["Cash"]["required"] = json!([])),
            "no required string property",
        ),
        (
            with(&|d| d["Cash"]["properties"]["kind"] = json!({"const": "card"})),
            "no required string property",
        ),
        (
            with(&|d| d["Cash"]["properties"]["kind"] = json!({"type": "string"})),
            "no required string property",
        ),
        (
            with(&|d| {
                d["Cash"]["properties"]["kind"] =
                    json!({"type": ["string", "null"], "enum": ["cash", null]})
            }),
            "no required string property",
        ),
        // Two properties would both do.
        (
            with(&|d| {
                for (k, v) in [("Card", "1"), ("Cash", "2")] {
                    d[k]["properties"]["v"] = json!({"const": v});
                    d[k]["required"] = json!(["kind", "v"]);
                }
            }),
            "several properties",
        ),
        // Branches that are not plain objects.
        (with(&|d| d["Cash"] = json!({"type": "string"})), "branch 1"),
        (
            with(&|d| {
                let b = d["Cash"].clone();
                d["Cash"] = json!({"allOf": [b, {"type": "object"}]});
            }),
            "branch 1",
        ),
        (
            with(&|d| d["Cash"]["properties"]["kind"]["x-pii"] = json!(true)),
            "no required string property",
        ),
    ] {
        assert_opaque(&s, "R", why);
    }
    let scalars = json!({"oneOf": [{"type": "string"}, {"type": "integer"}]});
    assert_opaque(
        &load(&doc(scalars, json!({})), Format::JsonSchema),
        "R",
        "branch 0",
    );
}

#[test]
fn a_recursive_union_is_not_unrolled() {
    let node = json!({"oneOf": [{"$ref": "#/$defs/Leaf"}, {"$ref": "#/$defs/Node"}]});
    let d = json!({
        "Leaf": obj(json!({"k": {"const": "leaf"}}), &["k"]),
        "Node": obj(json!({"k": {"const": "node"}, "next": node}), &["k", "next"]),
    });
    let s = load(&doc(node, d), Format::JsonSchema);
    let t = field(&s, "R", "u").0;
    // Whatever level the recursion is cut at, an opaque part remains and is reported.
    assert!(!t.opaque_parts().is_empty(), "{t:?}");
    assert!(s.diagnostics.iter().any(|d| d.code == "UNION_NOT_TAGGED"));
}

fn openapi(u: J, schemas: J) -> String {
    let mut all = schemas;
    all["R"] = json!({"type": "object", "properties": {"u": u}});
    json!({"openapi": "3.0.3", "info": {"title": "t", "version": "1"}, "paths": {}, "components": {"schemas": all}})
        .to_string()
}

#[test]
fn an_openapi_discriminator_names_the_tag() {
    let schemas = || {
        json!({
            "Card": obj(json!({"kind": {"type": "string"}, "last4": {"type": "string"}}), &["kind"]),
            "Cash": obj(json!({"kind": {"type": "string"}}), &["kind"]),
        })
    };
    let u = |disc: J| {
        json!({
            "oneOf": [{"$ref": "#/components/schemas/Card"}, {"$ref": "#/components/schemas/Cash"}],
            "discriminator": disc,
        })
    };
    // Without a mapping the tag is the schema name.
    let s = load(
        &openapi(u(json!({"propertyName": "kind"})), schemas()),
        Format::OpenApi,
    );
    assert_eq!(
        tags(&field(&s, "R", "u").0),
        ("kind".into(), vec!["Card".into(), "Cash".into()])
    );
    // An explicit mapping gives the tags, by reference or by name.
    let mapped = json!({"propertyName": "kind", "mapping": {
        "c": "#/components/schemas/Card", "credit": "Card", "money": "#/components/schemas/Cash"}});
    let s = load(&openapi(u(mapped), schemas()), Format::OpenApi);
    assert_eq!(tags(&field(&s, "R", "u").0).1, ["c", "credit", "money"]);
    // A mapping to something that is not a branch, a wrong property, values that disagree.
    let outside = json!({"propertyName": "kind", "mapping": {"x": "#/components/schemas/Other"}});
    let s = load(&openapi(u(outside), schemas()), Format::OpenApi);
    assert_opaque(&s, "R", "not a branch");
    let s = load(
        &openapi(u(json!({"propertyName": "type"})), schemas()),
        Format::OpenApi,
    );
    assert_opaque(&s, "R", "does not declare 'type'");
    let mut fixed = schemas();
    fixed["Card"]["properties"]["kind"] = json!({"type": "string", "enum": ["card"]});
    let wrong = json!({"propertyName": "kind", "mapping": {"credit": "#/components/schemas/Card"}});
    let s = load(&openapi(u(wrong), fixed), Format::OpenApi);
    assert_opaque(&s, "R", "disagree");
}

#[test]
fn a_graphql_union_of_objects_is_tagged_by_typename() {
    let sdl = "union Hit = Book | Author\nextend union Hit = Shop\ntype Book { title: String! }\ntype Author { name: String! }\ntype Shop { hits: [Hit!]! }\ntype Query { best: Hit, all: [Hit!]! }\n";
    let s = load(sdl, Format::Graphql);
    let (t, nullable) = field(&s, "Query", "best");
    assert_eq!(
        tags(&t),
        (
            "__typename".into(),
            vec!["Author".into(), "Book".into(), "Shop".into()]
        )
    );
    assert!(nullable);
    assert!(from_json_typed(&json!({"__typename": "Book", "title": "x"}), &t, "").is_ok());
    assert!(from_json_typed(&json!({"title": "x"}), &t, "").is_err());
    // The recursion through `Shop.hits` is cut, not unrolled.
    assert!(!t.opaque_parts().is_empty());

    let s = load(
        "union U = A | Missing\ntype A { x: Int! }\ntype Query { u: U }\n",
        Format::Graphql,
    );
    assert!(matches!(field(&s, "Query", "u").0, Ty::Opaque { .. }));
    assert!(s.diagnostics.iter().any(|d| d.code == "UNION_NOT_TAGGED"));
}

#[test]
fn patterns_keep_their_search_meaning_or_are_retained() {
    let text = json!({"title": "R", "type": "object", "properties": {
        "any": {"type": "string", "pattern": "[0-9]"},
        "whole": {"type": "string", "pattern": "^[A-Z]+$"},
        "look": {"type": "string", "pattern": "^(?!x).*$"},
        "id": {"type": "string", "x-identifier": "crm", "pattern": "\\p{Lu}+"},
    }})
    .to_string();
    let s = load(&text, Format::JsonSchema);
    let accepts = |f: &str, v: &str| from_json_typed(&json!(v), &field(&s, "R", f).0, "").is_ok();
    // JSON Schema patterns are not anchored.
    assert!(accepts("any", "abc1") && !accepts("any", "abc"));
    assert!(accepts("whole", "AB") && !accepts("whole", "ABc"));
    for (f, ptr) in [("look", "/properties/look"), ("id", "/properties/id")] {
        assert!(
            s.unsupported
                .iter()
                .any(|u| u.path == ptr && u.keyword == "pattern" && u.reason.contains("subset")),
            "{f}: {:?}",
            s.unsupported
        );
        assert!(
            matches!(
                field(&s, "R", f).0,
                Ty::String { pattern: None, .. } | Ty::Identifier { pattern: None, .. }
            ),
            "{f}"
        );
    }
}

#[test]
fn drift_reports_changes_of_union_cases_at_the_union() {
    let changes = |d: J, r: J| {
        drift::diff(
            &load(&doc(refs(), defs()), Format::JsonSchema),
            &load(&doc(r, d), Format::JsonSchema),
        )
        .changes
        .into_iter()
        .filter(|c| c.entity == "R")
        .map(|c| (c.path, c.kind, c.impact))
        .collect::<Vec<_>>()
    };
    let mut d = defs();
    d["Cash"]["properties"]["kind"] = json!({"enum": ["cash", "check"]});
    assert_eq!(
        changes(d, refs()),
        [
            ("u".into(), "union_cases_removed".into(), Impact::Narrowing),
            ("u".into(), "union_cases_added".into(), Impact::Widening),
        ]
    );
    let mut d = defs();
    d["Card"]["properties"]["last4"] = json!({"type": "string", "maxLength": 4});
    assert_eq!(
        changes(d, refs()),
        [("u".into(), "length_changed".into(), Impact::Narrowing)]
    );
    let mut d = defs();
    d["Cash"]["required"] = json!([]);
    assert!(
        changes(d, refs())
            .iter()
            .any(|c| c.1 == "type_changed" && c.2 == Impact::Breaking)
    );
}

#[test]
fn drift_follows_the_members_of_a_graphql_union() {
    let g = |title: &str| {
        let sdl = format!(
            "union Hit = Book | Shop\ntype Book {{ title: {title} }}\ntype Shop {{ name: String! }}\ntype Query {{ best: Hit }}\n"
        );
        load(&sdl, Format::Graphql)
    };
    let d = drift::diff(&g("String!"), &g("String"));
    let query: Vec<_> = d.changes.iter().filter(|c| c.entity == "Query").collect();
    assert_eq!(query.len(), 1, "{:?}", d.changes);
    assert_eq!(query[0].path, "best");
    assert_eq!(query[0].kind, "nullable_changed");
    assert_eq!(query[0].impact, Impact::Widening);
}
