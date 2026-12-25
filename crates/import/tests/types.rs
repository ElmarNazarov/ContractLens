//! Nullable items, charsets and timestamp profiles at import (CL-FR-03..07, CL-FR-26, CL-NFR-02):
//! they are produced only where the source schema states them exactly; anything else stays
//! opaque or retained as an unsupported constraint.
use contractlens_core::schema::{SchemaIr, Ty};
use contractlens_core::value::from_json_typed;
use contractlens_import::drift::{self, Impact};
use contractlens_import::{Format, ImportOptions, import};
use serde_json::{Value as J, json};

fn load(text: &str, f: Format) -> SchemaIr {
    import("s", text, f, &ImportOptions::new()).unwrap_or_else(|d| panic!("{text}: {d:?}"))
}

fn ty(s: &SchemaIr, entity: &str, name: &str) -> Ty {
    let t = s.resolve_entity(Some(entity)).unwrap();
    t.field_at(&[name.to_string()]).expect(name).ty.clone()
}

fn retained(s: &SchemaIr, path: &str, keyword: &str) -> bool {
    s.unsupported
        .iter()
        .any(|u| u.path == path && u.keyword == keyword)
}

/// JSON Schema with one property `v` and the definitions `defs`.
fn js(v: J, defs: J) -> SchemaIr {
    let d = json!({"title": "R", "type": "object", "properties": {"v": v}, "$defs": defs});
    load(&d.to_string(), Format::JsonSchema)
}

fn list(items: J) -> J {
    json!({"type": "array", "items": items})
}

/// The item type of a list and whether an item may be null.
fn item(t: &Ty) -> (Ty, bool) {
    match t {
        Ty::Vector { item, .. } => match &**item {
            Ty::Nullable { of } => ((**of).clone(), true),
            other => (other.clone(), false),
        },
        other => panic!("not a list: {other:?}"),
    }
}

fn accepts(t: &Ty, v: J) -> bool {
    from_json_typed(&v, t, "").is_ok()
}

fn ts(precision: Option<u32>) -> Ty {
    Ty::Timestamp {
        precision,
        offset: Default::default(),
    }
}

// ---------------------------------------------------------------- nullable items

#[test]
fn json_schema_items_that_allow_null_are_nullable_items() {
    let defs = json!({
        "Maybe": {"type": ["integer", "null"]},
        "Line": {"type": "object", "properties": {"sku": {"type": "string"}}, "required": ["sku"]},
    });
    for items in [
        json!({"type": ["integer", "null"]}),
        json!({"oneOf": [{"type": "integer"}, {"type": "null"}]}),
        json!({"anyOf": [{"type": "null"}, {"type": "integer"}]}),
        // The definition allows null, so the items do.
        json!({"$ref": "#/$defs/Maybe"}),
    ] {
        let s = js(list(items.clone()), defs.clone());
        let t = ty(&s, "R", "v");
        assert_eq!(item(&t), (Ty::int(), true), "{items}");
        assert!(accepts(&t, json!([1, null])), "{items}");
        assert!(!accepts(&t, json!([1, "x"])), "{items}");
        assert!(s.unsupported.is_empty(), "{items}: {:?}", s.unsupported);
    }
    let s = js(
        list(json!({"oneOf": [{"$ref": "#/$defs/Line"}, {"type": "null"}]})),
        defs.clone(),
    );
    let (of, nullable) = item(&ty(&s, "R", "v"));
    assert!(nullable && matches!(of, Ty::Record { .. }), "{of:?}");
    let s = js(list(json!({"enum": ["a", null]})), json!({}));
    assert_eq!(
        item(&ty(&s, "R", "v")),
        (
            Ty::Enum {
                values: vec!["a".into()]
            },
            true
        )
    );
    // Items without null are unchanged; an object schema that does not name its type accepts null.
    for (items, nullable) in [
        (json!({"$ref": "#/$defs/Line"}), false),
        (json!({"properties": {"sku": {"type": "string"}}}), true),
    ] {
        let s = js(list(items.clone()), defs.clone());
        assert_eq!(item(&ty(&s, "R", "v")).1, nullable, "{items}");
    }
}

#[test]
fn openapi_30_nullable_items_are_nullable_items() {
    let doc = |items: &str| {
        let y = format!(
            "openapi: 3.0.3\ninfo: {{title: t, version: '1'}}\npaths: {{}}\ncomponents:\n  schemas:\n    R:\n      type: object\n      properties:\n        v: {{type: array, items: {items}}}\n"
        );
        load(&y, Format::OpenApi)
    };
    let s = doc("{type: string, nullable: true}");
    assert_eq!(item(&ty(&s, "R", "v")), (Ty::string(), true));
    assert!(s.unsupported.is_empty(), "{:?}", s.unsupported);
    // The enum does not list null, so `nullable` does not make it legal.
    let s = doc("{type: string, nullable: true, enum: [a]}");
    let a = Ty::Enum {
        values: vec!["a".into()],
    };
    assert_eq!(item(&ty(&s, "R", "v")), (a, false));
    assert!(s.unsupported.is_empty(), "{:?}", s.unsupported);
}

#[test]
fn json_schema_items_are_not_nullable_when_a_keyword_refuses_null() {
    for items in [
        json!({"type": ["string", "null"], "enum": ["a"]}),
        json!({"type": "string", "enum": ["a", null]}),
        // null matches both branches, so `oneOf` refuses it.
        json!({"oneOf": [{"type": ["string", "null"], "enum": ["a", null]}, {"type": "null"}]}),
    ] {
        let s = js(list(items.clone()), json!({}));
        let t = ty(&s, "R", "v");
        assert!(accepts(&t, json!(["a"])), "{items}");
        assert!(!accepts(&t, json!([null])), "{items}");
        assert!(s.unsupported.is_empty(), "{items}: {:?}", s.unsupported);
    }
}

#[test]
fn json_schema_items_with_unmodeled_null_stay_opaque() {
    for items in [
        // No constraint at all.
        json!(true),
        json!({"type": ["number", "null"]}),
        json!({"type": ["string", "null"], "if": {"type": "null"}, "then": false}),
    ] {
        let s = js(list(items.clone()), json!({}));
        assert!(
            matches!(item(&ty(&s, "R", "v")), (Ty::Opaque { .. }, false)),
            "{items}"
        );
        assert!(retained(&s, "/properties/v", "items"), "{items}");
    }
    // A recursive definition ends the search for null.
    let s = js(
        list(json!({"$ref": "#/$defs/A"})),
        json!({"A": {"allOf": [{"$ref": "#/$defs/A"}]}}),
    );
    assert!(!item(&ty(&s, "R", "v")).1);
}

#[test]
fn graphql_lists_of_nullable_elements_are_nullable_items() {
    let s = load(
        "type T { a: [Int], b: [Int!], c: [[String]!]!, d: [[String]], l: [Line]! f: [Float] }\ntype Line { sku: String! }\n",
        Format::Graphql,
    );
    let int32 = Ty::Int {
        min: Some(i32::MIN as i64),
        max: Some(i32::MAX as i64),
    };
    assert_eq!(item(&ty(&s, "T", "a")), (int32.clone(), true));
    assert_eq!(item(&ty(&s, "T", "b")), (int32, false));
    let (inner, nullable) = item(&ty(&s, "T", "c"));
    assert!(!nullable);
    assert_eq!(item(&inner), (Ty::string(), true));
    let (inner, nullable) = item(&ty(&s, "T", "d"));
    assert!(nullable);
    assert_eq!(item(&inner), (Ty::string(), true));
    let l = ty(&s, "T", "l");
    assert!(accepts(&l, json!([null, {"sku": "a"}])));
    assert!(!accepts(&l, json!([{"sku": null}])));
    // An element that is not modeled keeps the whole list opaque.
    assert!(matches!(ty(&s, "T", "f"), Ty::Opaque { .. }));
}

/// A list whose items cannot be read stays one opaque field, which the runtime skips. As a list
/// of opaque items it would make every record with a non-empty list fail.
#[test]
fn graphql_nullable_lists_of_recursive_or_opaque_types_stay_opaque() {
    let s = load(
        "type User { name: String!, friends: [User], groups: [Group], tags: [Tag], x: [Any] }\ntype Group { members: [User], tag: [Tag] }\ntype Tag { t: String! }\ninterface Any { id: ID! }\n",
        Format::Graphql,
    );
    for (e, f) in [
        ("User", "friends"),
        ("User", "groups"),
        ("User", "x"),
        ("Group", "members"),
    ] {
        assert!(matches!(ty(&s, e, f), Ty::Opaque { .. }), "{e}.{f}");
    }
    assert!(item(&ty(&s, "User", "tags")).1 && item(&ty(&s, "Group", "tag")).1);
    let user = s.resolve_entity(Some("User")).unwrap();
    assert!(accepts(
        &user,
        json!({"name": "a", "friends": [{"name": "b"}], "groups": [], "tags": [null], "x": [{"id": "1"}]})
    ));
}

fn odata(version: &str, body: &str) -> SchemaIr {
    let x = format!(
        r#"<edmx:Edmx Version="{version}" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx"><edmx:DataServices><Schema Namespace="N" xmlns="http://docs.oasis-open.org/odata/ns/edm">{body}</Schema></edmx:DataServices></edmx:Edmx>"#
    );
    load(&x, Format::Odata)
}

#[test]
fn odata_collections_declared_nullable_have_nullable_items() {
    let s = odata(
        "4.0",
        r#"<ComplexType Name="C">
          <Property Name="a" Type="Collection(Edm.String)" Nullable="true" MaxLength="3"/>
          <Property Name="b" Type="Collection(Edm.String)" Nullable="false"/>
          <Property Name="c" Type="Collection(Edm.String)"/>
          <Property Name="d" Type="Collection(Edm.Double)" Nullable="true"/>
          <Property Name="e" Type="Collection(N.C)" Nullable="true"/>
        </ComplexType>"#,
    );
    let a = ty(&s, "C", "a");
    assert!(item(&a).1 && accepts(&a, json!([null, "abc"])) && !accepts(&a, json!(["abcd"])));
    assert!(!retained(&s, "C/a", "Nullable"));
    let c = s.resolve_entity(Some("C")).unwrap();
    assert!(!c.field_at(&["a".to_string()]).unwrap().nullable);
    assert_eq!(item(&ty(&s, "C", "b")), (Ty::string(), false));
    // Without the attribute the client cannot assume a default for the items; unmodeled and
    // recursive items stay opaque.
    for f in ["c", "d", "e"] {
        assert!(matches!(ty(&s, "C", f), Ty::Opaque { .. }), "{f}");
        assert!(retained(&s, &format!("C/{f}"), "Nullable"), "{f}");
    }
}

// ---------------------------------------------------------------- timestamp profiles

#[test]
fn sql_timestamp_precision_is_a_timestamp_profile() {
    let s = load(
        "CREATE TABLE t (a timestamptz(3), b timestamp(0) with time zone, c timestamptz, d timestamptz(9), e timestamp(3), f timestamptz(3)[]);",
        Format::SqlDdl,
    );
    assert_eq!(ty(&s, "t", "a"), ts(Some(3)));
    assert_eq!(ty(&s, "t", "b"), ts(Some(0)));
    assert_eq!(ty(&s, "t", "c"), ts(None));
    assert!(accepts(
        &ty(&s, "t", "a"),
        json!("2024-01-01T00:00:00.123Z")
    ));
    assert!(!accepts(
        &ty(&s, "t", "a"),
        json!("2024-01-01T00:00:00.1234Z")
    ));
    // PostgreSQL has at most 6 digits and silently lowers a larger precision.
    assert_eq!(ty(&s, "t", "d"), ts(None));
    assert!(retained(&s, "t.d", "PRECISION"), "{:?}", s.unsupported);
    assert_eq!(s.unsupported.len(), 1, "{:?}", s.unsupported);
    for f in ["e", "f"] {
        assert!(matches!(ty(&s, "t", f), Ty::Opaque { .. }), "{f}");
    }
}

#[test]
fn odata_date_time_offset_precision_is_a_timestamp_profile() {
    let s = odata(
        "4.0",
        r#"<ComplexType Name="C">
          <Property Name="a" Type="Edm.DateTimeOffset" Precision="3"/>
          <Property Name="b" Type="Edm.DateTimeOffset"/>
          <Property Name="c" Type="Edm.DateTimeOffset" Precision="12"/>
          <Property Name="d" Type="Collection(Edm.DateTimeOffset)" Precision="0" Nullable="false"/>
        </ComplexType>"#,
    );
    assert_eq!(ty(&s, "C", "a"), ts(Some(3)));
    assert_eq!(ty(&s, "C", "b"), ts(None));
    assert_eq!(item(&ty(&s, "C", "d")), (ts(Some(0)), false));
    // More digits than the runtime reads: not a profile, retained.
    assert_eq!(ty(&s, "C", "c"), ts(None));
    assert!(retained(&s, "C/c", "Precision"));
    assert_eq!(s.unsupported.len(), 1, "{:?}", s.unsupported);
}

// ---------------------------------------------------------------- charsets

fn string(t: &Ty) -> (u32, Option<u32>, Option<&str>, Option<&str>) {
    let Ty::String {
        min_len,
        max_len,
        pattern,
        charset,
        ..
    } = t
    else {
        panic!("not a string: {t:?}");
    };
    (*min_len, *max_len, pattern.as_deref(), charset.as_deref())
}

#[test]
fn a_pattern_of_one_repeated_class_is_a_charset_with_length_bounds() {
    let load = |v: J| ty(&js(v, json!({})), "R", "v");
    for (p, min, max, cs) in [
        ("^[A-Z]{3}$", 3, Some(3), "[A-Z]"),
        ("^[A-Z0-9]{2,5}$", 2, Some(5), "[A-Z0-9]"),
        ("^[^,]{2,}$", 2, None, "[^,]"),
        (r"^\d+$", 1, None, r"\d"),
        (r"^[\w\-]*$", 0, None, r"[\w\-]"),
        ("^[ab]?$", 0, Some(1), "[ab]"),
        ("^[ab]$", 1, Some(1), "[ab]"),
        ("^.+?$", 1, None, "."),
    ] {
        let t = load(json!({"type": "string", "pattern": p}));
        assert_eq!(string(&t), (min, max, None, Some(cs)), "{p}");
        // The same language as the pattern itself.
        let as_pattern = Ty::String {
            min_len: 0,
            max_len: None,
            pattern: Some(p.into()),
            format: None,
            charset: None,
        };
        for v in [
            "",
            "A",
            "a",
            "AB",
            "ABC",
            "ABCD",
            "ab",
            "12",
            "a-b",
            "a,b",
            "\n",
            "\u{661}",
            "\u{e9}\u{e9}",
        ] {
            assert_eq!(
                t.check_string(v).is_ok(),
                as_pattern.check_string(v).is_ok(),
                "{p} on {v:?}"
            );
        }
    }
    // The tighter of the pattern's and the declared bounds applies.
    let t = load(json!({"type": "string", "pattern": "^[a-z]+$", "minLength": 2, "maxLength": 6}));
    assert_eq!(string(&t), (2, Some(6), None, Some("[a-z]")));
    let t =
        load(json!({"type": "string", "pattern": "^[a-z]{3,4}$", "minLength": 1, "maxLength": 9}));
    assert_eq!(string(&t), (3, Some(4), None, Some("[a-z]")));
}

#[test]
fn other_patterns_stay_patterns() {
    for p in [
        "[A-Z]{3}",
        "^[A-Z]{3}",
        "[A-Z]{3}$",
        "^[A-Z][0-9]$",
        "^([A-Z])$",
        "^[A-Z]+|[0-9]$",
        "^a{3}$",
        "^$",
    ] {
        let s = js(json!({"type": "string", "pattern": p}), json!({}));
        let t = ty(&s, "R", "v");
        let (_, _, pattern, charset) = string(&t);
        assert!(pattern.is_some() && charset.is_none(), "{p}: {t:?}");
    }
    // Bounds that exclude each other leave an empty domain: nothing is rewritten.
    let s = js(
        json!({"type": "string", "pattern": "^[a-z]{3}$", "minLength": 5}),
        json!({}),
    );
    let t = ty(&s, "R", "v");
    assert_eq!(string(&t), (5, None, Some("^[a-z]{3}$"), None));
    // An identifier has no charset.
    let s = js(
        json!({"type": "string", "x-identifier": "crm", "pattern": "^[0-9]{4}$"}),
        json!({}),
    );
    assert!(
        matches!(ty(&s, "R", "v"), Ty::Identifier { pattern: Some(p), .. } if p == "^[0-9]{4}$")
    );
    // Outside the certified subset: retained.
    let s = js(json!({"type": "string", "pattern": r"^\p{L}+$"}), json!({}));
    assert!(retained(&s, "/properties/v", "pattern"));
}

// ---------------------------------------------------------------- drift and limits

fn changes(a: &SchemaIr, b: &SchemaIr, entity: &str) -> Vec<(String, String, Impact)> {
    drift::diff(a, b)
        .changes
        .into_iter()
        .filter(|c| c.entity == entity)
        .map(|c| (c.path, c.kind, c.impact))
        .collect()
}

#[test]
fn drift_compares_nullable_items_and_what_they_refer_to() {
    let g = |field: &str, sku: &str| {
        load(
            &format!("type T {{ v: {field} }}\ntype Line {{ sku: {sku} }}\n"),
            Format::Graphql,
        )
    };
    let one = |path: &str, kind: &str, i: Impact| vec![(path.to_string(), kind.to_string(), i)];
    let (plain, nullable) = (g("[Line!]", "String!"), g("[Line]", "String!"));
    assert_eq!(
        changes(&plain, &nullable, "T"),
        one("v[]", "nullable_changed", Impact::Widening)
    );
    assert_eq!(
        changes(&nullable, &plain, "T"),
        one("v[]", "nullable_changed", Impact::Narrowing)
    );
    // A change inside the referenced item type reaches the entity that lists it.
    assert_eq!(
        changes(&nullable, &g("[Line]", "String"), "T"),
        one("v[].sku", "nullable_changed", Impact::Widening)
    );
}

#[test]
fn nullable_items_count_against_the_node_budget() {
    let props: serde_json::Map<String, J> = (0..300)
        .map(|i| {
            let items = json!({"type": ["object", "null"], "properties": {"a": {"type": "string"}, "b": {"type": "string"}}});
            (format!("p{i}"), list(items))
        })
        .collect();
    let d = json!({"title": "R", "type": "object", "properties": props}).to_string();
    let r = import("s", &d, Format::JsonSchema, &ImportOptions::new());
    assert_eq!(
        r.err().map(|e| e[0].code.clone()),
        Some("LIMIT_NODES".into())
    );
}

#[test]
fn union_cases_count_against_the_node_budget() {
    // 200 fields, each a union of two cases with a field: 1 + 200 * (1 + 2 tags + 2 * 2) nodes.
    let case = |k: &str| json!({"type": "object", "required": ["k"], "properties": {"k": {"const": k}, "x": {"type": "string"}}});
    let n = |fields: usize| {
        let props: serde_json::Map<String, J> = (0..fields)
            .map(|i| (format!("p{i}"), json!({"oneOf": [case("a"), case("b")]})))
            .collect();
        let d = json!({"title": "R", "type": "object", "properties": props}).to_string();
        import("s", &d, Format::JsonSchema, &ImportOptions::new())
            .err()
            .map(|e| e[0].code.clone())
    };
    assert_eq!(n(200), Some("LIMIT_NODES".into()));
    assert_eq!(n(142), None);
}

// ---------------------------------------------------------------- null of a field

/// Whether the field `v` accepts null, and whether anything was retained.
fn null_field(v: J, defs: J) -> (bool, bool) {
    let s = js(v, defs);
    let t = s.resolve_entity(Some("R")).unwrap();
    let f = t.field_at(&["v".to_string()]).unwrap();
    (f.nullable, !s.unsupported.is_empty())
}

#[test]
fn a_field_is_nullable_exactly_when_all_its_keywords_accept_null() {
    let defs = || {
        json!({
            "Maybe": {"type": ["string", "null"]},
            "Never": {"type": "string"},
            "A": {"$ref": "#/$defs/B"},
            "B": {"allOf": [{"$ref": "#/$defs/Maybe"}]},
        })
    };
    for (v, nullable) in [
        (json!({"$ref": "#/$defs/Maybe"}), true),
        (json!({"$ref": "#/$defs/A", "description": "d"}), true),
        (json!({"allOf": [{"$ref": "#/$defs/A"}]}), true),
        (
            json!({"anyOf": [{"$ref": "#/$defs/Maybe"}, {"type": "null"}]}),
            true,
        ),
        (json!({"$ref": "#/$defs/Never"}), false),
        (
            json!({"oneOf": [{"$ref": "#/$defs/Never"}, {"type": "null"}]}),
            true,
        ),
        // null matches both branches.
        (
            json!({"oneOf": [{"$ref": "#/$defs/Maybe"}, {"type": "null"}]}),
            false,
        ),
        (json!({"type": ["string", "null"], "enum": ["a"]}), false),
        (json!({"type": "string", "enum": ["a", null]}), false),
        (
            json!({"type": ["string", "null"], "enum": ["a", null]}),
            true,
        ),
        (json!({"enum": ["a", null]}), true),
        (json!({"type": ["string", "null"], "const": "a"}), false),
        (json!({"enum": ["a", "b", null], "const": "a"}), false),
        // Without `type` nothing refuses null.
        (json!({"properties": {"x": {"type": "string"}}}), true),
        (
            json!({"oneOf": [{"properties": {"x": {"type": "string"}}}, {"type": "null"}]}),
            false,
        ),
    ] {
        assert_eq!(null_field(v.clone(), defs()), (nullable, false), "{v}");
    }
}

#[test]
fn null_that_is_not_settled_is_widened_and_retained() {
    let defs = || {
        json!({
            "Maybe": {"type": ["string", "null"]},
            "If": {"type": ["string", "null"], "if": {"type": "null"}, "then": false},
        })
    };
    for v in [
        // Keywords next to `$ref` count in some dialects only.
        json!({"$ref": "#/$defs/Maybe", "type": "string"}),
        json!({"$ref": "#/$defs/If"}),
    ] {
        assert_eq!(null_field(v.clone(), defs()), (true, true), "{v}");
        let s = js(v.clone(), defs());
        assert!(
            s.unsupported.iter().any(|u| u.path == "/properties/v"),
            "{v}: {:?}",
            s.unsupported
        );
    }
    // A keyword that refuses null settles it, whatever the others say.
    let v = json!({"type": "string", "not": {"minLength": 3}});
    assert_eq!(null_field(v, defs()), (false, true));
}

#[test]
fn values_that_satisfy_only_one_of_enum_const_and_type_are_not_accepted() {
    let s = js(json!({"enum": ["a", "b"], "const": "a"}), json!({}));
    assert_eq!(
        ty(&s, "R", "v"),
        Ty::Enum {
            values: vec!["a".into()]
        }
    );
    let s = js(json!({"type": "integer", "enum": ["a"]}), json!({}));
    assert!(retained(&s, "/properties/v", "type"));
}

#[test]
fn null_in_openapi_follows_the_version() {
    let null = |version: &str, v: &str| {
        let y = format!(
            "openapi: {version}\ninfo: {{title: t, version: '1'}}\npaths: {{}}\ncomponents:\n  schemas:\n    Maybe: {{type: string, nullable: true}}\n    Obj: {{type: object, required: [k], properties: {{k: {{type: string, enum: [o]}}}}}}\n    Alt: {{type: object, required: [k], properties: {{k: {{type: string, enum: [p]}}}}}}\n    R:\n      type: object\n      properties:\n        v: {v}\n"
        );
        let s = load(&y, Format::OpenApi);
        let t = s.resolve_entity(Some("R")).unwrap();
        let f = t.field_at(&["v".to_string()]).unwrap();
        (f.nullable, !s.unsupported.is_empty())
    };
    let (o, m) = ("3.0.3", "{$ref: '#/components/schemas/Maybe'}");
    assert_eq!(null(o, m), (true, false));
    // `nullable` is not a keyword in 3.1; it is retained at the definition.
    assert_eq!(null("3.1.0", m), (false, true));
    assert_eq!(
        null(o, "{type: string, nullable: true, enum: [a]}"),
        (false, false)
    );
    assert_eq!(
        null(o, "{type: string, nullable: true, enum: [a, null]}"),
        (true, false)
    );
    // 3.0 has no `const`: it does not refuse null for certain.
    assert_eq!(
        null(o, "{type: string, nullable: true, const: a}"),
        (true, true)
    );
    // The branches refuse null; `nullable` cannot add it back.
    let union = "oneOf: [{$ref: '#/components/schemas/Obj'}, {$ref: '#/components/schemas/Alt'}]";
    assert_eq!(
        null(o, &format!("{{type: object, nullable: true, {union}}}")),
        (false, false)
    );
    assert_eq!(
        null(o, &format!("{{nullable: true, {union}}}")),
        (false, true)
    );
}

#[test]
fn null_of_an_approved_remote_definition_reaches_the_field() {
    let remote = r##"{"$defs": {"M": {"$ref": "#/$defs/N"}, "N": {"type": ["string", "null"]}, "S": {"type": "string"}}}"##;
    let mut opts = ImportOptions::new();
    opts.approved_refs.insert(
        "https://x.test/d.json".into(),
        (
            contractlens_core::digest::sha256(remote.as_bytes()),
            remote.into(),
        ),
    );
    // `A` is converted before `Z`, which is the first schema that reads the document.
    let d = json!({"title": "R", "type": "object", "$defs": {
        "A": {"type": "object", "properties": {"v": {"$ref": "#/$defs/Z"}}},
        "Z": {"$ref": "https://x.test/d.json#/$defs/M"},
    }, "properties": {
        "v": {"$ref": "https://x.test/d.json#/$defs/M"},
        "s": {"$ref": "https://x.test/d.json#/$defs/S"},
    }})
    .to_string();
    let s = import("s", &d, Format::JsonSchema, &opts).unwrap();
    let nullable = |e: &str, f: &str| {
        let t = s.resolve_entity(Some(e)).unwrap();
        t.field_at(&[f.to_string()]).unwrap().nullable
    };
    assert!(nullable("R", "v") && nullable("A", "v") && !nullable("R", "s"));
    assert!(s.unsupported.is_empty(), "{:?}", s.unsupported);
}

/// Values that the source accepts and its record type has no place for are reported once each.
#[test]
fn object_schemas_that_accept_other_values_are_reported() {
    let codes = |d: J| {
        let s = load(&d.to_string(), Format::JsonSchema);
        let mut c: Vec<(String, String)> = s
            .diagnostics
            .iter()
            .map(|d| (d.code.clone(), d.path.clone()))
            .collect();
        c.sort();
        c
    };
    let props = json!({"v": {"type": "string"}});
    let one = |code: &str, path: &str| vec![(code.to_string(), path.to_string())];
    assert_eq!(
        codes(json!({"title": "R", "type": "object", "properties": props})),
        vec![]
    );
    assert_eq!(
        codes(json!({"title": "R", "type": ["object", "null"], "properties": props})),
        one("SCHEMA_RECORD_NULLABLE", "")
    );
    assert_eq!(
        codes(json!({"title": "R", "properties": props})),
        one("SCHEMA_TYPE_ASSUMED", "")
    );
    assert_eq!(
        codes(json!({"title": "R", "type": "object", "properties": {"v": {"properties": props}}})),
        one("SCHEMA_TYPE_ASSUMED", "/properties/v")
    );
}
