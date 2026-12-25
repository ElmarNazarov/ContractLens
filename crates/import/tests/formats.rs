//! Per-format importer behaviour (CL-FR-03..06, CL-FR-26): distinct entity names, `nullable`
//! by dialect, OpenAPI payload coverage, numeric facets, spans, deprecation, SQL/GraphQL/CSV/
//! OData constructs that restrict values, and drift impacts of annotations.
use contractlens_core::diag::Severity;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_import::drift::{self, Impact};
use contractlens_import::{Format, ImportOptions, import};

fn opts() -> ImportOptions {
    ImportOptions::new()
}

fn field<'a>(t: &'a Ty, name: &str) -> &'a Field {
    t.field_at(&[name.to_string()])
        .unwrap_or_else(|| panic!("no field {name} in {t:?}"))
}

fn has_unsupported(s: &SchemaIr, path: &str, keyword: &str) -> bool {
    s.unsupported
        .iter()
        .any(|u| u.path == path && u.keyword == keyword)
}

fn has_diag(s: &SchemaIr, code: &str) -> bool {
    s.diagnostics.iter().any(|d| d.code == code)
}

fn resolve(s: &SchemaIr, e: &str) -> Ty {
    s.resolve_entity(Some(e)).unwrap()
}

fn odata(schemas: &str) -> String {
    format!(
        r#"<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx" xmlns:sap="http://www.sap.com/Protocols/SAPData">
<edmx:Reference Uri="https://oasis-tcs.github.io/odata-vocabularies/vocabularies/Org.OData.Core.V1.xml"><edmx:Include Namespace="Org.OData.Core.V1" Alias="Core"/></edmx:Reference>
<edmx:DataServices>
{schemas}
</edmx:DataServices></edmx:Edmx>"#
    )
}

// ---------------------------------------------------------------- entity names (importers#3)

#[test]
fn json_schema_root_title_equal_to_a_definition_keeps_the_definition() {
    let text = r##"{"title":"Line","type":"object","properties":{"x":{"type":"boolean"}},
      "$defs":{"Line":{"type":"object","properties":{"sku":{"type":"string"}}},
               "Order":{"type":"object","properties":{"lines":{"type":"array","items":{"$ref":"#/$defs/Line"}}}}}}"##;
    let s = import("j", text, Format::JsonSchema, &opts()).unwrap();
    let order = resolve(&s, "Order");
    let Ty::Vector { item, .. } = &field(&order, "lines").ty else {
        panic!()
    };
    assert!(item.field_at(&["sku".into()]).is_some(), "{item:?}");
    // The root gets a distinct deterministic name and a warning.
    assert_eq!(s.root.as_deref(), Some("Line_2"));
    assert!(resolve(&s, "Line_2").field_at(&["x".into()]).is_some());
    assert!(has_diag(&s, "SCHEMA_NAME_COLLISION"));
}

#[test]
fn json_schema_root_that_is_a_local_ref_is_that_definition() {
    let text = r##"{"title":"Order","$ref":"#/$defs/Order",
      "$defs":{"Order":{"type":"object","properties":{"id":{"type":"string"}}}}}"##;
    let s = import("j", text, Format::JsonSchema, &opts()).unwrap();
    assert_eq!(s.root.as_deref(), Some("Order"));
    assert_eq!(s.entities.len(), 1);
    assert!(matches!(
        field(&resolve(&s, "Order"), "id").ty,
        Ty::String { .. }
    ));
    assert!(!has_diag(&s, "SCHEMA_REF"), "{:?}", s.diagnostics);
}

#[test]
fn json_schema_defs_and_definitions_with_one_name_stay_distinct() {
    let text = r##"{"title":"R","type":"object",
      "properties":{"a":{"$ref":"#/$defs/X"},"b":{"$ref":"#/definitions/X"},"c":{"$ref":"#/definitions/Y"}},
      "$defs":{"X":{"type":"string"}},"definitions":{"X":{"type":"boolean"}}}"##;
    let s = import("j", text, Format::JsonSchema, &opts()).unwrap();
    let r = resolve(&s, "R");
    assert!(matches!(field(&r, "a").ty, Ty::String { .. }));
    assert_eq!(field(&r, "b").ty, Ty::Bool);
    // A reference to a definition that does not exist never resolves to another one.
    assert!(matches!(field(&r, "c").ty, Ty::Opaque { .. }));
    assert!(s.entities.contains_key("X") && s.entities.contains_key("X_2"));
    assert!(has_diag(&s, "SCHEMA_NAME_COLLISION"));
}

#[test]
fn openapi_generated_payload_names_never_replace_components() {
    let y = r#"{"openapi":"3.0.3","paths":{"/o":{"post":{"operationId":"createOrder",
      "requestBody":{"content":{"application/json":{"schema":{"type":"object","properties":{"qty":{"type":"boolean"}}}}}},
      "responses":{}}}},
      "components":{"schemas":{"createOrder_request":{"type":"object","properties":{"kept":{"type":"string"}}}}}}"#;
    let s = import("api", y, Format::OpenApi, &opts()).unwrap();
    assert!(
        resolve(&s, "createOrder_request")
            .field_at(&["kept".into()])
            .is_some()
    );
    assert!(
        resolve(&s, "createOrder_request_2")
            .field_at(&["qty".into()])
            .is_some()
    );
    assert!(has_diag(&s, "SCHEMA_NAME_COLLISION"));
}

#[test]
fn sql_tables_of_two_schemas_and_a_table_named_like_an_enum_stay_distinct() {
    let sql = r#"
        CREATE TABLE public.orders (id integer);
        CREATE TABLE archive.orders (code text);
        CREATE TYPE status AS ENUM ('a', 'b');
        CREATE TABLE status (s status, o public.status);
    "#;
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    assert!(field(&resolve(&s, "public_orders"), "id").ty.is_numeric());
    assert!(matches!(
        field(&resolve(&s, "archive_orders"), "code").ty,
        Ty::String { .. }
    ));
    assert!(!s.entities.contains_key("orders"));
    assert!(matches!(&s.entities["status_type"], Ty::Enum { values } if values.len() == 2));
    let t = &s.entities["status"];
    assert_eq!(
        field(t, "s").ty,
        Ty::Ref {
            name: "status_type".into()
        }
    );
    // A qualified type that names no declared enum is not guessed.
    assert!(matches!(field(t, "o").ty, Ty::Opaque { .. }));
    assert!(has_diag(&s, "SCHEMA_NAME_COLLISION"));
    // The same qualified table twice is an error, never "last one wins".
    let e = import(
        "db",
        "CREATE TABLE a.t (x int); CREATE TABLE a.t (y int);",
        Format::SqlDdl,
        &opts(),
    )
    .unwrap_err();
    assert_eq!(e[0].code, "SQL_DUPLICATE_DEFINITION");
}

#[test]
fn odata_types_of_two_namespaces_stay_distinct_and_resolve_by_namespace_or_alias() {
    let x = odata(
        r#"<Schema Namespace="Sales.A" Alias="a" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <EntityType Name="Order"><Property Name="x" Type="Edm.String"/></EntityType>
  <ComplexType Name="Holder"><Property Name="o" Type="a.Order"/><Property Name="p" Type="B.Order"/></ComplexType>
</Schema>
<Schema Namespace="B" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <EntityType Name="Order"><Property Name="y" Type="Edm.Int32"/></EntityType>
</Schema>"#,
    );
    let s = import("o", &x, Format::Odata, &opts()).unwrap();
    assert!(s.entities.contains_key("Sales_A_Order") && s.entities.contains_key("B_Order"));
    assert!(!s.entities.contains_key("Order"));
    let h = &s.entities["Holder"];
    assert_eq!(
        field(h, "o").ty,
        Ty::Ref {
            name: "Sales_A_Order".into()
        }
    );
    assert_eq!(
        field(h, "p").ty,
        Ty::Ref {
            name: "B_Order".into()
        }
    );
    assert!(has_diag(&s, "SCHEMA_NAME_COLLISION"));
}

// ---------------------------------------------------------------- nullable by dialect (importers#4)

fn oas(version: &str, schema: &str) -> SchemaIr {
    let y = format!(r#"{{"openapi":"{version}","components":{{"schemas":{{"R":{schema}}}}}}}"#);
    import("api", &y, Format::OpenApi, &opts()).unwrap()
}

#[test]
fn nullable_is_honoured_only_in_openapi_30_schemas_with_a_type() {
    let r = r#"{"type":"object","properties":{"s":{"type":"string","nullable":true}}}"#;
    let s30 = oas("3.0.3", r);
    assert!(field(&resolve(&s30, "R"), "s").nullable);
    assert!(s30.unsupported.is_empty(), "{:?}", s30.unsupported);
    let s31 = oas("3.1.0", r);
    assert!(!field(&resolve(&s31, "R"), "s").nullable);
    assert!(has_unsupported(
        &s31,
        "/components/schemas/R/properties/s",
        "nullable"
    ));
    let w = s31
        .diagnostics
        .iter()
        .find(|d| d.code == "SCHEMA_NULLABLE_DIALECT")
        .expect("dialect warning");
    assert_eq!(w.severity, Severity::Warning);
    // OAS 3.1 nullability is `type: [T, "null"]`.
    let s = oas(
        "3.1.0",
        r#"{"type":"object","properties":{"s":{"type":["string","null"]}}}"#,
    );
    assert!(field(&resolve(&s, "R"), "s").nullable);
    // Plain JSON Schema: not a keyword either.
    let j = import(
        "j",
        r#"{"title":"R","type":"object","properties":{"s":{"type":"string","nullable":true}}}"#,
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    assert!(!field(&resolve(&j, "R"), "s").nullable);
    assert!(has_unsupported(&j, "/properties/s", "nullable"));
    // OAS 3.0 ignores siblings of $ref, and `nullable` without `type` (3.0.3).
    let s = import(
        "api",
        r##"{"openapi":"3.0.3","info":{"title":"t","version":"1"},"paths":{},"components":{"schemas":{
             "S":{"type":"string"},
             "R":{"type":"object","properties":{"a":{"$ref":"#/components/schemas/S","nullable":true},
             "b":{"allOf":[{"$ref":"#/components/schemas/S"}],"nullable":true}}}}}}"##,
        Format::OpenApi,
        &opts(),
    )
    .unwrap();
    let r = resolve(&s, "R");
    assert!(!field(&r, "a").nullable && !field(&r, "b").nullable);
    assert!(has_unsupported(
        &s,
        "/components/schemas/R/properties/a",
        "nullable"
    ));
    assert!(has_unsupported(
        &s,
        "/components/schemas/R/properties/b",
        "nullable"
    ));
}

// ---------------------------------------------------------------- OpenAPI payloads and spans

const OAS31: &str = include_str!("fixtures/orders-oas31.yaml");

fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("{needle}"))
        + 1
}

#[test]
fn openapi_31_payloads_through_refs_and_json_media_types() {
    let s = import("api", OAS31, Format::OpenApi, &opts()).unwrap();
    for e in [
        "Order",
        "createOrder_request",
        "createOrder_response_201",
        "createOrder_response_400",
        "getOrder_response_200",
    ] {
        assert!(s.entities.contains_key(e), "{e}: {:?}", s.entities.keys());
    }
    // `type: [string, "null"]` is nullable in 3.1; the 3.0 keyword is not.
    let p = resolve(&s, "createOrder_response_400");
    assert!(field(&p, "detail").nullable);
    let req = resolve(&s, "createOrder_request");
    assert!(!field(&req, "note").nullable);
    // readOnly/writeOnly: optional (present in one direction only) and retained.
    assert!(!field(&req, "id").required && !field(&req, "secret").required);
    assert!(field(&req, "cents").required);
    let body = "/components/requestBodies/NewOrder/content/application~1json/schema";
    assert!(has_unsupported(
        &s,
        &format!("{body}/properties/id"),
        "readOnly"
    ));
    assert!(has_unsupported(
        &s,
        &format!("{body}/properties/secret"),
        "writeOnly"
    ));
    assert!(field(&req, "old").deprecated && !field(&req, "cents").deprecated);
    // A non-JSON media type and an unresolved reference are retained with pointers.
    assert!(has_unsupported(
        &s,
        "/paths/~1orders/post/responses/406/content/text~1csv",
        "content"
    ));
    assert!(has_unsupported(
        &s,
        "/paths/~1legacy/get/responses/200",
        "$ref"
    ));
    // Unknown keywords inside components keep their pointer.
    assert!(has_unsupported(
        &s,
        "/components/schemas/Order/properties/tags",
        "contains"
    ));
    // Source lines come from the YAML document.
    let cents = field(&req, "cents").source.as_ref().unwrap();
    assert_eq!(cents.line, Some(line_of(OAS31, "cents:")));
}

#[test]
fn json_schema_diagnostics_and_fields_carry_source_lines() {
    let text = "{\n  \"title\": \"R\",\n  \"type\": \"object\",\n  \"properties\": {\n    \"a\": {\"type\": \"boolean\"},\n    \"remote\": {\"$ref\": \"https://elsewhere.test/s.json\"}\n  }\n}\n";
    let s = import("j", text, Format::JsonSchema, &opts()).unwrap();
    let r = resolve(&s, "R");
    assert_eq!(field(&r, "a").source.as_ref().unwrap().line, Some(5));
    let d = s
        .diagnostics
        .iter()
        .find(|d| d.code == "REF_REMOTE_DENIED")
        .unwrap();
    assert_eq!(d.span.as_ref().map(|s| s.line), Some(6));
}

#[test]
fn odata_properties_carry_source_lines() {
    let x = odata(
        r#"<Schema Namespace="N" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <ComplexType Name="C">
    <Property Name="a" Type="Edm.String"/>
  </ComplexType>
</Schema>"#,
    );
    let s = import("o", &x, Format::Odata, &opts()).unwrap();
    let a = field(&s.entities["C"], "a").source.as_ref().unwrap().line;
    assert_eq!(a, Some(line_of(&x, "Name=\"a\"")));
    let e = import(
        "o",
        "<edmx:Edmx Version=\"4.0\">\n<a>\n</b>",
        Format::Odata,
        &opts(),
    )
    .unwrap_err();
    assert_eq!(e[0].code, "XML_SYNTAX");
    assert!(e[0].span.is_some());
}

// ---------------------------------------------------------------- numeric facets (#18, core#21)

fn js_field(schema: &str) -> (SchemaIr, Field) {
    let s = import(
        "j",
        &format!(r#"{{"title":"R","type":"object","properties":{{"v":{schema}}}}}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    let f = field(&resolve(&s, "R"), "v").clone();
    (s, f)
}

#[test]
fn numeric_facets_are_never_truncated_or_silently_narrowed() {
    let (s, f) = js_field(r#"{"type":"number","multipleOf":0.01}"#);
    assert!(matches!(
        f.ty,
        Ty::Decimal {
            precision: 18,
            scale: 2,
            ..
        }
    ));
    assert!(has_diag(&s, "DECIMAL_PRECISION_DEFAULT"));
    // Unbounded, the defaulted precision narrows the JSON number's domain (core#21).
    assert!(has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
    // Bounds within 18 digits: the default precision narrows nothing.
    let (s, _) = js_field(r#"{"type":"number","multipleOf":0.01,"minimum":0,"maximum":1000}"#);
    assert!(has_diag(&s, "DECIMAL_PRECISION_DEFAULT"));
    assert!(!has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
    let (s, _) = js_field(r#"{"type":"number","multipleOf":0.01,"x-precision":12}"#);
    assert!(!has_diag(&s, "DECIMAL_PRECISION_DEFAULT"));
    assert!(!has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
    let (s, f) = js_field(r#"{"type":"number","multipleOf":0.01,"x-precision":30}"#);
    assert!(matches!(f.ty, Ty::Decimal { precision: 18, .. }));
    assert!(has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
    // u64 facets beyond u32: max -> unbounded and retained; min -> clamped and retained.
    let (s, f) = js_field(r#"{"type":"array","items":{"type":"boolean"},"maxItems":4294967296}"#);
    assert!(
        matches!(f.ty, Ty::Vector { max_len: None, .. }),
        "{:?}",
        f.ty
    );
    assert!(has_unsupported(&s, "/properties/v", "maxItems"));
    let (s, f) = js_field(r#"{"type":"string","minLength":4294967296}"#);
    assert!(
        matches!(
            f.ty,
            Ty::String {
                min_len: u32::MAX,
                ..
            }
        ),
        "{:?}",
        f.ty
    );
    assert!(has_unsupported(&s, "/properties/v", "minLength"));
    let (_, f) = js_field(r#"{"type":"number","x-scale":4294967298}"#);
    assert!(matches!(f.ty, Ty::Opaque { .. }), "{:?}", f.ty);
    // An unbounded JSON integer is limited to 64 bits: noted.
    let (s, _) = js_field(r#"{"type":"integer"}"#);
    assert!(has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
    for declared in [
        r#"{"type":"integer","format":"int64"}"#,
        r#"{"type":"integer","minimum":0,"maximum":10}"#,
    ] {
        let (s, _) = js_field(declared);
        assert!(!has_diag(&s, "SCHEMA_NUMERIC_NARROWED"), "{declared}");
    }
}

// ---------------------------------------------------------------- SQL (#6, #16)

fn sql_table(cols: &str) -> (SchemaIr, Ty) {
    let s = import(
        "db",
        &format!("CREATE TABLE t ({cols});"),
        Format::SqlDdl,
        &opts(),
    )
    .unwrap();
    let t = s.entities["t"].clone();
    (s, t)
}

#[test]
fn sql_char_without_length_is_one_character() {
    let (_, t) =
        sql_table("a char, b character, c nchar, d character varying, e char(3), f varchar");
    for (c, n) in [
        ("a", Some(1)),
        ("b", Some(1)),
        ("c", Some(1)),
        ("d", None),
        ("e", Some(3)),
        ("f", None),
    ] {
        assert!(
            matches!(field(&t, c).ty, Ty::String { max_len, .. } if max_len == n),
            "{c}: {:?}",
            field(&t, c).ty
        );
    }
}

#[test]
fn sql_check_in_intersects_with_the_column_type() {
    let (s, t) = sql_table(
        "a varchar(2) CHECK (a IN ('abc', 'ab')), \
         b enum('x','y') CHECK (b IN ('x', 'z')), \
         c text CHECK (c IN ('p', 'q')) CHECK (c IN ('q', 'r')), \
         d date CHECK (d IN ('2024-01-01')), \
         e varchar(1) CHECK (e IN ('long'))",
    );
    let en = |c: &str| match &field(&t, c).ty {
        Ty::Enum { values } => values.clone(),
        other => panic!("{c}: {other:?}"),
    };
    assert_eq!(en("a"), ["ab"]);
    assert_eq!(en("b"), ["x"]);
    assert_eq!(en("c"), ["q"]);
    // Other column kinds keep their type; an empty intersection is never an empty enum.
    assert_eq!(field(&t, "d").ty, Ty::Date);
    assert!(matches!(
        field(&t, "e").ty,
        Ty::String {
            max_len: Some(1),
            ..
        }
    ));
    let checks = s
        .unsupported
        .iter()
        .filter(|u| u.keyword == "CHECK")
        .count();
    assert_eq!(checks, 2, "{:?}", s.unsupported);
}

#[test]
fn sql_arrays_defaults_derived_tables_and_negative_scales() {
    let (s, t) = sql_table(
        "a text[], b integer[3][], c integer ARRAY, d integer ARRAY[4], \
         n numeric(5,-2), k integer DEFAULT 0",
    );
    for c in ["a", "b", "c", "d", "n"] {
        assert!(
            matches!(field(&t, c).ty, Ty::Opaque { .. }),
            "{c}: {:?}",
            field(&t, c).ty
        );
    }
    // DEFAULT does not restrict values: noted, not retained.
    assert!(field(&t, "k").ty.is_numeric());
    assert!(
        !s.unsupported.iter().any(|u| u.keyword == "DEFAULT"),
        "{:?}",
        s.unsupported
    );
    let d = s
        .diagnostics
        .iter()
        .find(|d| d.code == "SQL_DEFAULT_IGNORED")
        .unwrap();
    assert_eq!(d.severity, Severity::Info);
    let sql = r#"
        CREATE TABLE parent (id integer);
        CREATE TABLE child (x integer) INHERITS (parent);
        CREATE TABLE copy (LIKE parent INCLUDING ALL);
        CREATE TABLE p1 PARTITION OF parent FOR VALUES IN (1);
    "#;
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    for (e, k) in [
        ("child", "INHERITS"),
        ("copy", "LIKE"),
        ("p1", "PARTITION OF"),
    ] {
        assert!(matches!(s.entities[e], Ty::Opaque { .. }), "{e}");
        assert!(has_unsupported(&s, e, k), "{e}: {:?}", s.unsupported);
    }
}

// ---------------------------------------------------------------- GraphQL (#7, #12, #15)

#[test]
fn graphql_schema_extensions_and_defaults_lex_and_skip_correctly() {
    let sdl = r#"
        extend schema @link(url: "https://specs.apollo.dev/federation/v2.3", import: ["@key"])
        type A @key(fields: "id") { id: ID! m: [[Int!]!]! }
        union U = A | B
        extend union U = C
        type B { y: Int }
        type C { z: Int }
        directive @auth(role: String = "x") on FIELD_DEFINITION
        input I { a: Int = 123, b: Int = -5, c: Float = 1.5e3, d: [Int!] = [1, 2], e: String = "x" }
        type T { f(arg: Int = 42, g: [Int] = [-1]): Int }
    "#;
    let s = import("g", sdl, Format::Graphql, &opts()).unwrap();
    for e in ["A", "B", "C", "I", "T"] {
        assert!(s.entities.contains_key(e), "{e}");
    }
    let a = &s.entities["A"];
    let Ty::Vector { item, .. } = &field(a, "m").ty else {
        panic!()
    };
    assert!(matches!(**item, Ty::Vector { .. }));
    let i = &s.entities["I"];
    assert!(!field(i, "a").required && !field(i, "b").required);
    // Schema, `extend schema` and directive definitions are noted, not unsupported; @key and
    // @link do not restrict values.
    assert!(s.unsupported.is_empty(), "{:?}", s.unsupported);
    assert!(has_diag(&s, "GRAPHQL_SKIPPED"));
}

#[test]
fn graphql_type_enum_and_scalar_directives_are_retained_and_scalars_need_specified_by() {
    let sdl = r#"
        input Pay @oneOf { card: String, iban: String }
        enum S { A @custom B @deprecated(reason: "use A") }
        scalar DateTime
        scalar Instant @specifiedBy(url: "https://scalars.graphql.org/andimarek/date-time")
        scalar Money @currency(code: "EUR")
        type T { t: DateTime, i: Instant, m: Money, old: Int @deprecated, s: S }
    "#;
    let s = import("g", sdl, Format::Graphql, &opts()).unwrap();
    assert!(has_unsupported(&s, "Pay", "@oneOf"));
    assert!(has_unsupported(&s, "S.A", "@custom"));
    assert!(has_unsupported(&s, "Money", "@currency"));
    let t = &s.entities["T"];
    assert!(
        matches!(field(t, "t").ty, Ty::Opaque { .. }),
        "named DateTime only"
    );
    assert_eq!(field(t, "i").ty, Ty::timestamp());
    assert!(field(t, "old").deprecated && !field(t, "t").deprecated);
    assert_eq!(s.deprecated_values["S"], ["B"]);
}

// ---------------------------------------------------------------- deprecation (#12)

#[test]
fn odata_core_revisions_mark_deprecation_and_are_not_retained() {
    let rev = r#"<Annotation Term="Core.Revisions"><Collection><Record><PropertyValue Property="Kind" EnumMember="Core.RevisionKind/Deprecated"/><PropertyValue Property="Description" String="old"/></Record></Collection></Annotation>"#;
    let x = odata(&format!(
        r#"<Schema Namespace="N" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <EnumType Name="St"><Member Name="Old">{rev}</Member><Member Name="New"/></EnumType>
  <ComplexType Name="C">
    <Property Name="a" Type="Edm.String">{rev}</Property>
    <Property Name="b" Type="Edm.String"/>
    <Property Name="c" Type="Edm.String"/>
  </ComplexType>
  <Annotations Target="N.C/c">{rev}</Annotations>
</Schema>"#
    ));
    let s = import("o", &x, Format::Odata, &opts()).unwrap();
    let c = &s.entities["C"];
    assert!(field(c, "a").deprecated && !field(c, "b").deprecated && field(c, "c").deprecated);
    assert_eq!(s.deprecated_values["St"], ["Old"]);
    assert!(s.unsupported.is_empty(), "{:?}", s.unsupported);
}

#[test]
fn deprecation_changes_are_drift_that_needs_reverification() {
    let a = import(
        "a",
        r#"{"title":"R","type":"object","properties":{"x":{"type":"string"}}}"#,
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    let b = import(
        "b",
        r#"{"title":"R","type":"object","properties":{"x":{"type":"string","deprecated":true}}}"#,
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    let c = drift::diff(&a, &b).changes;
    assert!(
        c.iter().any(|c| c.kind == "deprecated_changed"
            && c.path == "x"
            && c.impact == Impact::Reverify),
        "{c:?}"
    );
    let g = |d: &str| {
        import(
            "g",
            &format!("enum S {{ A {d} B }}"),
            Format::Graphql,
            &opts(),
        )
        .unwrap()
    };
    let c = drift::diff(&g(""), &g("@deprecated")).changes;
    assert!(
        c.iter().any(|c| c.kind == "deprecated_changed"
            && c.entity == "S"
            && c.impact == Impact::Reverify),
        "{c:?}"
    );
}

// ---------------------------------------------------------------- drift on annotations (#8)

#[test]
fn annotation_changes_that_change_handling_are_breaking_and_meaning_needs_reverification() {
    let with = |ann: &str| {
        import(
            "a",
            &format!(
                r#"{{"title":"R","type":"object","properties":{{"x":{{"type":"string"{ann}}}}}}}"#
            ),
            Format::JsonSchema,
            &opts(),
        )
        .unwrap()
    };
    let impact = |a: &str, b: &str| -> Vec<Impact> {
        drift::diff(&with(a), &with(b))
            .changes
            .iter()
            .filter(|c| c.kind == "annotation_changed")
            .map(|c| c.impact)
            .collect()
    };
    assert_eq!(impact("", r#","x-pii":true"#), [Impact::Breaking]);
    assert_eq!(
        impact(
            r#","x-currency-field":"cur""#,
            r#","x-currency-field":"ccy""#
        ),
        [Impact::Breaking]
    );
    for k in ["x-meaning", "x-equality", "x-authority"] {
        assert_eq!(
            impact(&format!(r#","{k}":"a""#), &format!(r#","{k}":"b""#)),
            [Impact::Reverify],
            "{k}"
        );
    }
    assert!(drift::is_pii_change(
        &drift::diff(&with(""), &with(r#","x-pii":true"#)).changes[0]
    ));
}

// ---------------------------------------------------------------- OData facets (#20)

#[test]
fn odata_value_restricting_facets_are_retained_and_vendor_attributes_ignored() {
    let x = odata(
        r#"<Schema Namespace="N" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <ComplexType Name="C">
    <Property Name="a" Type="Edm.String" Unicode="false"/>
    <Property Name="t" Type="Edm.DateTimeOffset" Precision="12"/>
    <Property Name="f" Type="Edm.String" MaxLength="4" FixedLength="true"/>
    <Property Name="v" Type="Edm.String" sap:Nullable="false" sap:MaxLength="2"/>
  </ComplexType>
</Schema>"#,
    );
    let s = import("o", &x, Format::Odata, &opts()).unwrap();
    assert!(has_unsupported(&s, "C/a", "Unicode"));
    assert!(has_unsupported(&s, "C/t", "Precision"));
    assert!(has_unsupported(&s, "C/f", "FixedLength"));
    let v = field(&s.entities["C"], "v");
    assert!(
        v.nullable && matches!(v.ty, Ty::String { max_len: None, .. }),
        "{v:?}"
    );
}

// ---------------------------------------------------------------- CSV (#17, core#21)

#[test]
fn csv_samples_are_checked_against_declared_types() {
    let text = "id:int;amount:decimal(5,2);flag:bool;d:date\n1;1.50;true;2024-01-31\nx;1,50;yes;31.12.2024\n";
    let s = import("c", text, Format::Csv, &opts()).unwrap();
    let on_line_3 = |code: &str| {
        s.diagnostics
            .iter()
            .filter(|d| d.code == code && d.span.as_ref().map(|s| s.line) == Some(3))
            .count()
    };
    assert_eq!(on_line_3("CSV_SAMPLE_TYPE"), 2, "{:?}", s.diagnostics);
    assert_eq!(on_line_3("CSV_CULTURE"), 2, "{:?}", s.diagnostics);
    assert!(has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
}

#[test]
fn csv_quoted_cells_may_span_lines() {
    let text = "id:int,note:string\n1,\"first\nsecond, with comma\"\n2,\"say \"\"hi\"\"\"\n";
    let s = import("c", text, Format::Csv, &opts()).unwrap();
    assert!(!has_diag(&s, "CSV_ROW_WIDTH"), "{:?}", s.diagnostics);
    assert!(!has_diag(&s, "CSV_SAMPLE_TYPE"), "{:?}", s.diagnostics);
    let r = contractlens_import::csv::records("1,\"a\nb\"\n2,c\n", ',', 2, 10);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0], (2, vec!["1".to_string(), "a\nb".to_string()]));
    assert_eq!(r[1].0, 4);
}

#[test]
fn csv_partially_typed_headers_are_rejected() {
    let e = import("c", "id:int,name\n1,a\n", Format::Csv, &opts()).unwrap_err();
    assert_eq!(e[0].code, "CSV_PARTIAL_TYPES");
}

#[test]
fn csv_rows_convert_strictly() {
    let s = import(
        "c",
        "id:int,flag:bool,opt:bool?,name:string\n",
        Format::Csv,
        &opts(),
    )
    .unwrap();
    let ty = &s.entities["Row"];
    let row = |cells: &[&str]| {
        let r: Vec<String> = cells.iter().map(|c| c.to_string()).collect();
        contractlens_import::csv::row_to_json(&r, ty)
    };
    assert_eq!(
        row(&["7", "true", "", ""]).unwrap(),
        serde_json::json!({"id": 7, "flag": true, "opt": null, "name": ""})
    );
    assert!(row(&["7", "yes", "", "n"]).is_err(), "only true/false");
    assert!(
        row(&["7", "", "", "n"]).is_err(),
        "empty is null only when nullable"
    );
    assert!(row(&["x", "true", "", "n"]).is_err());
    assert!(row(&["7", "true"]).is_err(), "missing cells");
}

#[test]
fn csv_inferred_decimals_note_the_default_precision() {
    let mut o = opts();
    o.csv_infer = true;
    let s = import("c", "a,b\n1.25,3\n2.5,4\n", Format::Csv, &o).unwrap();
    assert!(has_diag(&s, "DECIMAL_PRECISION_DEFAULT"));
    assert!(has_diag(&s, "SCHEMA_NUMERIC_NARROWED"));
}
