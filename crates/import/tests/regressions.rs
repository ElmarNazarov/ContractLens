//! Regression tests for importer and drift defects: constraints that a chosen IR shape cannot
//! carry must be recorded as unsupported (never silently dropped), and drift must report every
//! semantic change with an impact that does not under-classify narrowing.
use contractlens_core::schema::{SchemaIr, Ty};
use contractlens_import::drift::{self, Impact};
use contractlens_import::{Format, ImportOptions, import};

fn opts() -> ImportOptions {
    ImportOptions::new()
}

fn field<'a>(t: &'a Ty, name: &str) -> &'a contractlens_core::schema::Field {
    t.field_at(&[name.to_string()])
        .unwrap_or_else(|| panic!("no field {name}"))
}

fn has_unsupported(s: &SchemaIr, path: &str, keyword: &str) -> bool {
    s.unsupported
        .iter()
        .any(|u| u.path == path && u.keyword == keyword)
}

fn js(props: &str) -> String {
    format!(r#"{{"title":"R","type":"object","properties":{{{props}}}}}"#)
}

// ---------------------------------------------------------------- drift

fn diff_props(a: &str, b: &str) -> Vec<drift::Change> {
    let a = import("a", &js(a), Format::JsonSchema, &opts()).unwrap();
    let b = import("b", &js(b), Format::JsonSchema, &opts()).unwrap();
    drift::diff(&a, &b).changes
}

#[test]
fn drift_reports_string_min_len_and_format() {
    let c = diff_props(
        r#""s":{"type":"string"}"#,
        r#""s":{"type":"string","minLength":4}"#,
    );
    assert!(
        c.iter()
            .any(|c| c.path == "s" && c.kind == "length_changed" && c.impact == Impact::Narrowing),
        "{c:?}"
    );
}

#[test]
fn drift_reports_string_format_changes() {
    // No importer sets a string format; a hand-built schema IR can carry one.
    let mk = |format: Option<&str>| {
        let mut s = SchemaIr::new("x", "schema-ir", "", "d".into());
        s.entities.insert(
            "R".into(),
            Ty::String {
                min_len: 0,
                max_len: None,
                pattern: None,
                format: format.map(String::from),
                charset: None,
            },
        );
        s
    };
    let fc = |a, b| -> Vec<Impact> {
        drift::diff(&mk(a), &mk(b))
            .changes
            .into_iter()
            .filter(|c| c.kind == "format_changed")
            .map(|c| c.impact)
            .collect()
    };
    assert_eq!(fc(None, Some("email")), vec![Impact::Narrowing]);
    assert_eq!(fc(Some("email"), None), vec![Impact::Widening]);
    assert_eq!(fc(Some("email"), Some("uri")), vec![Impact::Breaking]);
    assert!(fc(Some("email"), Some("email")).is_empty());
}

#[test]
fn drift_reports_decimal_fraction_digits() {
    let mk = |mfd: Option<u32>| {
        let mut s = SchemaIr::new("x", "schema-ir", "", "d".into());
        s.entities.insert(
            "R".into(),
            Ty::Decimal {
                precision: 10,
                scale: 4,
                min: None,
                max: None,
                max_fraction_digits: mfd,
            },
        );
        s
    };
    let c = drift::diff(&mk(None), &mk(Some(2))).changes;
    assert!(
        c.iter()
            .any(|c| c.kind == "fraction_digits_changed" && c.impact == Impact::Narrowing),
        "{c:?}"
    );
    let c = drift::diff(&mk(Some(2)), &mk(None)).changes;
    assert!(c.iter().any(|c| c.impact == Impact::Widening), "{c:?}");
}

#[test]
fn drift_reports_unsupported_and_root_changes() {
    let c = diff_props(
        r#""n":{"type":"integer","multipleOf":5}"#,
        r#""n":{"type":"integer","multipleOf":7}"#,
    );
    assert!(
        c.iter()
            .any(|c| c.kind.starts_with("unsupported") && c.impact == Impact::Breaking),
        "{c:?}"
    );
    let a = import(
        "a",
        &js(r#""n":{"type":"integer"}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    let mut b = a.clone();
    b.entities.insert("Other".into(), Ty::Bool);
    b.root = Some("Other".into());
    let c = drift::diff(&a, &b).changes;
    assert!(
        c.iter()
            .any(|c| c.kind == "root_changed" && c.impact == Impact::Breaking),
        "{c:?}"
    );
}

#[test]
fn drift_mixed_bounds_are_breaking() {
    let c = diff_props(
        r#""n":{"type":"integer","minimum":0,"maximum":100}"#,
        r#""n":{"type":"integer","minimum":-10,"maximum":50}"#,
    );
    let r: Vec<_> = c.iter().filter(|c| c.kind == "range_changed").collect();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].impact, Impact::Breaking);
    let c = diff_props(
        r#""d":{"type":"number","multipleOf":0.01,"minimum":0,"maximum":100}"#,
        r#""d":{"type":"number","multipleOf":0.01,"minimum":-10,"maximum":50}"#,
    );
    assert!(
        c.iter()
            .any(|c| c.kind == "range_changed" && c.impact == Impact::Breaking),
        "{c:?}"
    );
    let c = diff_props(
        r#""v":{"type":"array","items":{"type":"string"},"maxItems":5,"uniqueItems":true}"#,
        r#""v":{"type":"array","items":{"type":"string"},"maxItems":3}"#,
    );
    assert!(
        c.iter()
            .any(|c| c.kind == "cardinality_changed" && c.impact == Impact::Breaking),
        "{c:?}"
    );
    let c = diff_props(
        r#""s":{"type":"string","minLength":2,"maxLength":5}"#,
        r#""s":{"type":"string","minLength":1,"maxLength":4}"#,
    );
    assert!(
        c.iter()
            .any(|c| c.kind == "length_changed" && c.impact == Impact::Breaking),
        "{c:?}"
    );
    // Pure widening stays widening.
    let c = diff_props(
        r#""n":{"type":"integer","minimum":0,"maximum":100}"#,
        r#""n":{"type":"integer","minimum":-10,"maximum":200}"#,
    );
    assert!(c.iter().all(|c| c.impact == Impact::Widening), "{c:?}");
}

// ---------------------------------------------------------------- JSON Schema

#[test]
fn jsonschema_allof_siblings_are_not_dropped() {
    let s = import(
        "x",
        &js(r#""h":{"type":"object","properties":{"x":{"type":"string"}},"allOf":[{"required":["x"]},{"properties":{"x":{"maxLength":2}}}]}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    assert!(
        has_unsupported(&s, "/properties/h", "allOf"),
        "{:?}",
        s.unsupported
    );

    let s = import(
        "x",
        &js(r#""f":{"allOf":[{"type":"string"}],"maxLength":3,"pattern":"^a+$"},"g":{"oneOf":[{"type":"string"},{"type":"null"}],"maxLength":3}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    assert!(
        has_unsupported(&s, "/properties/f", "maxLength"),
        "{:?}",
        s.unsupported
    );
    assert!(has_unsupported(&s, "/properties/f", "pattern"));
    assert!(has_unsupported(&s, "/properties/g", "maxLength"));
}

#[test]
fn jsonschema_integer_bounds_do_not_wrap() {
    let s = import(
        "x",
        &js(r#""a":{"type":"integer","maximum":18446744073709551615},"b":{"type":"integer","minimum":0,"maximum":1e19},"c":{"type":"integer","minimum":1e-50,"maximum":1e60}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    let t = s.resolve_entity(Some("R")).unwrap();
    for f in ["a", "b", "c"] {
        let Ty::Int { min, max } = field(&t, f).ty else {
            panic!("{f}")
        };
        assert!(max.is_none_or(|m| m >= 0), "{f}: max wrapped to {max:?}");
        assert!(min.is_none_or(|m| m >= 0), "{f}: min {min:?}");
        if let (Some(a), Some(b)) = (min, max) {
            assert!(a <= b, "{f}: empty domain");
        }
    }
    assert!(has_unsupported(&s, "/properties/a", "maximum"));
    // Bounds that cannot be represented exactly are retained, not dropped.
    assert_eq!(
        field(&t, "c").ty,
        Ty::Int {
            min: None,
            max: None
        }
    );
    assert!(has_unsupported(&s, "/properties/c", "minimum"));
    assert!(has_unsupported(&s, "/properties/c", "maximum"));
}

#[test]
fn jsonschema_exclusive_integer_bounds_at_i64_limits_are_retained() {
    let s = import(
        "x",
        &js(concat!(
            r#""a":{"type":"integer","exclusiveMinimum":9223372036854775807},"#,
            r#""b":{"type":"integer","exclusiveMaximum":-9223372036854775808},"#,
            r#""c":{"type":"integer","minimum":9223372036854775807,"exclusiveMinimum":true},"#,
            r#""d":{"type":"integer","maximum":-9223372036854775808,"exclusiveMaximum":true}"#
        )),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    // The bound cannot be represented one step further; the side stays unbounded (a wider
    // domain) but the dropped bound is retained as unsupported, never silently lost.
    assert!(
        has_unsupported(&s, "/properties/a", "exclusiveMinimum"),
        "{:?}",
        s.unsupported
    );
    assert!(has_unsupported(&s, "/properties/b", "exclusiveMaximum"));
    assert!(has_unsupported(&s, "/properties/c", "exclusiveMinimum"));
    assert!(has_unsupported(&s, "/properties/d", "exclusiveMaximum"));
}

#[test]
fn jsonschema_multipleof_with_x_scale_is_retained() {
    let s = import(
        "x",
        &js(r#""c":{"type":"number","x-scale":2,"multipleOf":0.05},"d":{"type":"number","x-scale":2,"multipleOf":0.01}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    assert!(has_unsupported(&s, "/properties/c", "multipleOf"));
    assert!(!has_unsupported(&s, "/properties/d", "multipleOf"));
}

#[test]
fn jsonschema_string_keywords_not_consumed_are_retained() {
    let s = import(
        "x",
        &js(r#""d":{"type":"string","x-identifier":"crm","minLength":3,"format":"uuid"},"e":{"type":"string","format":"date","pattern":"^2024-.*$","maxLength":4}"#),
        Format::JsonSchema,
        &opts(),
    )
    .unwrap();
    assert!(has_unsupported(&s, "/properties/d", "minLength"));
    assert!(has_unsupported(&s, "/properties/d", "format"));
    assert!(has_unsupported(&s, "/properties/e", "pattern"));
    assert!(has_unsupported(&s, "/properties/e", "maxLength"));
}

#[test]
fn approved_remote_ref_does_not_collide_with_local_definitions() {
    let remote = r##"{"$defs":{"Address":{"type":"object","required":["zip"],"properties":{"zip":{"type":"string","maxLength":5},"line":{"$ref":"#/$defs/Line"}}},"Line":{"type":"integer"}}}"##;
    let main = r##"{"title":"R","type":"object","properties":{
        "ship":{"$ref":"https://ex.test/remote.json#/$defs/Address"},
        "home":{"$ref":"#/$defs/Address"}},
      "$defs":{"Address":{"type":"object","properties":{"street":{"type":"string"}}},"Line":{"type":"boolean"}}}"##;
    let mut o = opts();
    o.approved_refs.insert(
        "https://ex.test/remote.json".into(),
        (
            contractlens_core::digest::sha256(remote.as_bytes()),
            remote.into(),
        ),
    );
    let s = import("x", main, Format::JsonSchema, &o).unwrap();
    let t = s.resolve_entity(Some("R")).unwrap();
    let ship = &field(&t, "ship").ty;
    assert!(ship.field_at(&["zip".into()]).is_some(), "{ship:?}");
    assert!(ship.field_at(&["street".into()]).is_none());
    // A local ref inside the remote document resolves against the remote document.
    assert!(matches!(
        ship.field_at(&["line".into()]).unwrap().ty,
        Ty::Int { .. }
    ));
    let home = &field(&t, "home").ty;
    assert!(home.field_at(&["street".into()]).is_some(), "{home:?}");
    assert!(matches!(s.entities["Line"], Ty::Bool));
}

// ---------------------------------------------------------------- GraphQL

#[test]
fn graphql_extensions_are_merged() {
    let sdl = "enum Status { ACTIVE }\nextend enum Status { ARCHIVED }\ntype Order { id: ID! }\nextend type Order { total: Int! }\n";
    let s = import("g", sdl, Format::Graphql, &opts()).unwrap();
    assert_eq!(
        s.entities["Status"],
        Ty::Enum {
            values: vec!["ACTIVE".into(), "ARCHIVED".into()]
        }
    );
    let t = s.resolve_entity(Some("Order")).unwrap();
    assert!(field(&t, "total").required);
    // An extension of an undeclared type is not silently dropped.
    let s = import(
        "g",
        "type A { x: Int }\nextend type Missing { y: Int }\n",
        Format::Graphql,
        &opts(),
    )
    .unwrap();
    assert!(s.unsupported.iter().any(|u| u.keyword == "extend"));
}

#[test]
fn graphql_input_presence_follows_nullability_and_defaults() {
    let sdl = "input OrderIn { note: String qty: Int! = 1 id: ID! }\ntype Out { note: String }\n";
    let s = import("g", sdl, Format::Graphql, &opts()).unwrap();
    let t = s.resolve_entity(Some("OrderIn")).unwrap();
    assert!(!field(&t, "note").required && field(&t, "note").nullable);
    assert!(!field(&t, "qty").required && !field(&t, "qty").nullable);
    assert!(field(&t, "id").required);
    let t = s.resolve_entity(Some("Out")).unwrap();
    assert!(field(&t, "note").required);
}

// ---------------------------------------------------------------- SQL DDL

#[test]
fn sql_column_attributes_are_modeled_or_retained() {
    let sql = "CREATE TABLE t (id int unsigned NOT NULL, email varchar(50) UNIQUE COLLATE utf8mb4_bin, n bigint DEFAULT now() NOT NULL);\nALTER TABLE t ADD CONSTRAINT c1 CHECK (id < 5);";
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    let t = s.resolve_entity(Some("t")).unwrap();
    assert_eq!(
        field(&t, "id").ty,
        Ty::Int {
            min: Some(0),
            max: Some(u32::MAX as i64)
        }
    );
    assert!(!field(&t, "n").nullable);
    assert!(
        has_unsupported(&s, "t.email", "UNIQUE"),
        "{:?}",
        s.unsupported
    );
    assert!(has_unsupported(&s, "t.email", "COLLATE"));
    assert!(s.unsupported.iter().any(|u| u.keyword == "ALTER TABLE"));
    // DEFAULT expressions are skipped as a whole; a default never restricts values, so it is
    // noted (SQL_DEFAULT_IGNORED), not retained.
    assert!(
        !s.unsupported.iter().any(|u| u.path == "t.n"),
        "{:?}",
        s.unsupported
    );
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "SQL_DEFAULT_IGNORED" && d.path == "t.n")
    );
}

#[test]
fn sql_column_named_key_is_a_column() {
    let sql =
        "CREATE TABLE t (key varchar(10) NOT NULL, index int, KEY idx_k (key), INDEX (index));";
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    let t = s.resolve_entity(Some("t")).unwrap();
    assert!(!field(&t, "key").nullable);
    assert!(field(&t, "index").nullable);
    assert_eq!(
        s.unsupported
            .iter()
            .filter(|u| u.keyword == "table constraint")
            .count(),
        2
    );
}

/// A MySQL index whose name is also a type name is an index, not a column named KEY.
#[test]
fn sql_index_named_like_a_type_is_an_index() {
    let sql = "CREATE TABLE t (id int NOT NULL, d date, u varchar(36), KEY date (d), KEY uuid USING BTREE (u));";
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    let Ty::Record { fields, .. } = s.resolve_entity(Some("t")).unwrap() else {
        panic!("record expected")
    };
    let names: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["id", "d", "u"]);
}

#[test]
fn sql_decimal_checks_keep_the_tighter_bound() {
    let sql = "CREATE TABLE t (price numeric(10,2) CHECK (price >= 10) CHECK (price >= 0) CHECK (price <= 5.5) CHECK (price <= 100));";
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    let t = s.resolve_entity(Some("t")).unwrap();
    let Ty::Decimal { min, max, .. } = &field(&t, "price").ty else {
        panic!()
    };
    assert_eq!(min.as_deref(), Some("10"));
    assert_eq!(max.as_deref(), Some("5.5"));
}

// ---------------------------------------------------------------- OData

#[test]
fn odata_collection_facets_and_validation_annotations() {
    let xml = r#"<?xml version="1.0"?>
<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx">
 <edmx:DataServices><Schema Namespace="ERP" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <EntityType Name="Order">
   <Property Name="Tags" Type="Collection(Edm.String)" MaxLength="5" Nullable="false"/>
   <Property Name="Notes" Type="Collection(Edm.String)"/>
   <Property Name="Code" Type="Edm.String">
     <Annotation Term="Org.OData.Validation.V1.Pattern" String="^[A-Z]+$"/>
   </Property>
  </EntityType>
  <Annotations Target="ERP.Order/Tags"><Annotation Term="Validation.AllowedValues"/></Annotations>
 </Schema></edmx:DataServices></edmx:Edmx>"#;
    let s = import("o", xml, Format::Odata, &opts()).unwrap();
    let t = s.resolve_entity(Some("Order")).unwrap();
    let Ty::Vector { item, .. } = &field(&t, "Tags").ty else {
        panic!()
    };
    assert!(matches!(
        **item,
        Ty::String {
            max_len: Some(5),
            ..
        }
    ));
    // v4: Nullable applies to the items; without it nothing is known about them.
    assert!(matches!(field(&t, "Notes").ty, Ty::Opaque { .. }));
    assert!(!field(&t, "Notes").nullable);
    assert!(
        has_unsupported(&s, "Order/Code", "Org.OData.Validation.V1.Pattern"),
        "{:?}",
        s.unsupported
    );
    assert!(has_unsupported(
        &s,
        "ERP.Order/Tags",
        "Validation.AllowedValues"
    ));
}

#[test]
fn odata_aliased_and_unknown_annotation_terms_are_retained() {
    let xml = r#"<?xml version="1.0"?>
<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx">
 <edmx:Reference Uri="https://oasis-tcs.github.io/odata-vocabularies/vocabularies/Org.OData.Validation.V1.xml">
  <edmx:Include Namespace="Org.OData.Validation.V1" Alias="V"/>
 </edmx:Reference>
 <edmx:Reference Uri="https://oasis-tcs.github.io/odata-vocabularies/vocabularies/Org.OData.Core.V1.xml">
  <edmx:Include Namespace="Org.OData.Core.V1" Alias="C"/>
 </edmx:Reference>
 <edmx:Reference Uri="https://example.com/vocab.xml">
  <edmx:Include Namespace="Acme.Rules.V1" Alias="Acme"/>
 </edmx:Reference>
 <edmx:Reference Uri="https://sap.github.io/odata-vocabularies/vocabularies/UI.xml">
  <edmx:Include Namespace="com.sap.vocabularies.UI.v1" Alias="UI"/>
 </edmx:Reference>
 <edmx:Reference Uri="https://sap.github.io/odata-vocabularies/vocabularies/Common.xml">
  <edmx:Include Namespace="com.sap.vocabularies.Common.v1" Alias="Common"/>
 </edmx:Reference>
 <edmx:DataServices><Schema Namespace="ERP" Alias="E" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <EntityType Name="Order">
   <Property Name="Code" Type="Edm.String">
     <Annotation Term="V.Pattern" String="^[A-Z]+$"/>
     <Annotation Term="C.Description" String="order code"/>
     <Annotation Term="Common.Label" String="Code"/>
     <Annotation Term="UI.Hidden" Bool="false"/>
   </Property>
   <Property Name="Qty" Type="Edm.Int32">
     <Annotation Term="Acme.Positive" Bool="true"/>
   </Property>
  </EntityType>
  <Annotations Target="E.Order/Qty"><Annotation Term="V.Minimum" Int="1"/></Annotations>
 </Schema></edmx:DataServices></edmx:Edmx>"#;
    let s = import("o", xml, Format::Odata, &opts()).unwrap();
    // The alias resolves to the vocabulary namespace.
    assert!(
        has_unsupported(&s, "Order/Code", "Org.OData.Validation.V1.Pattern"),
        "{:?}",
        s.unsupported
    );
    assert!(has_unsupported(
        &s,
        "E.Order/Qty",
        "Org.OData.Validation.V1.Minimum"
    ));
    // A term of an unknown vocabulary is not modeled either, so it is retained.
    assert!(has_unsupported(&s, "Order/Qty", "Acme.Rules.V1.Positive"));
    // Documentation and presentation terms do not constrain values.
    assert!(
        !s.unsupported
            .iter()
            .any(|u| u.keyword.ends_with("Description")
                || u.keyword.ends_with("Label")
                || u.keyword.starts_with("com.sap.vocabularies.UI.v1.")),
        "{:?}",
        s.unsupported
    );
}

// ---------------------------------------------------------------- CSV

#[test]
fn csv_duplicate_columns_are_rejected() {
    let e = import("c", "a:int,a:string\n1,x\n", Format::Csv, &opts()).unwrap_err();
    assert_eq!(e[0].code, "CSV_DUPLICATE_COLUMN");
}

#[test]
fn csv_semicolon_header_with_decimal_arguments() {
    let s = import(
        "c",
        "id:id;amount:decimal(12,2)\n1;2.00\n",
        Format::Csv,
        &opts(),
    )
    .unwrap();
    let t = s.resolve_entity(None).unwrap();
    assert!(matches!(
        field(&t, "amount").ty,
        Ty::Decimal { scale: 2, .. }
    ));
}

// ---------------------------------------------------------------- formats

#[test]
fn sqlddl_format_name_is_accepted() {
    assert_eq!(Format::parse("sqlddl"), Some(Format::SqlDdl));
    for f in [
        Format::JsonSchema,
        Format::OpenApi,
        Format::Graphql,
        Format::SqlDdl,
        Format::Odata,
        Format::Csv,
        Format::SchemaIr,
    ] {
        assert_eq!(Format::parse(f.name()), Some(f));
    }
}
