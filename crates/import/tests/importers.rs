//! CL-T-02..CL-T-06 and CL-T-25 (schema-level drift).
use contractlens_core::diag::Severity;
use contractlens_core::schema::Ty;
use contractlens_import::{Format, ImportOptions, drift, import};

fn opts() -> ImportOptions {
    ImportOptions::new()
}

fn field<'a>(t: &'a Ty, name: &str) -> &'a contractlens_core::schema::Field {
    t.field_at(&[name.to_string()])
        .unwrap_or_else(|| panic!("no field {name}"))
}

const JS: &str = r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Order",
  "type": "object",
  "additionalProperties": false,
  "required": ["id", "amount", "status"],
  "properties": {
    "id": {"type": "string", "maxLength": 12, "x-identity": true},
    "amount": {"type": "number", "multipleOf": 0.001, "minimum": 0, "x-unit": "EUR"},
    "status": {"enum": ["pending", "reserved", "shipped"]},
    "note": {"type": ["string", "null"]},
    "created": {"type": "string", "format": "date-time"},
    "email": {"type": "string", "format": "email", "x-pii": true},
    "lines": {"type": "array", "items": {"$ref": "#/$defs/Line"}, "maxItems": 5},
    "weird": {"type": "string", "contentEncoding": "base64"},
    "remote": {"$ref": "https://evil.example/schema.json#/defs/X"},
    "ratio": {"type": "number"}
  },
  "$defs": {"Line": {"type": "object", "properties": {"sku": {"type": "string"}, "qty": {"type": "integer", "minimum": 1, "maximum": 99}}, "required": ["sku", "qty"]}}
}"##;

#[test]
fn json_schema_import_keeps_unknowns_and_denies_remote_refs() {
    let s = import("order", JS, Format::JsonSchema, &opts()).unwrap();
    let t = s.resolve_entity(Some("Order")).unwrap();
    assert!(matches!(
        field(&t, "amount").ty,
        Ty::Decimal { scale: 3, .. }
    ));
    assert_eq!(field(&t, "amount").annotations.unit.as_deref(), Some("EUR"));
    assert!(field(&t, "id").annotations.identity && field(&t, "id").required);
    assert!(field(&t, "note").nullable && !field(&t, "note").required);
    assert!(matches!(field(&t, "status").ty, Ty::Enum { .. }));
    assert_eq!(field(&t, "created").ty, Ty::timestamp());
    assert!(field(&t, "email").annotations.pii);
    let Ty::Vector {
        item,
        max_len: Some(5),
        ..
    } = &field(&t, "lines").ty
    else {
        panic!()
    };
    assert!(matches!(
        field(item, "qty").ty,
        Ty::Int {
            min: Some(1),
            max: Some(99)
        }
    ));
    // Unknown keyword retained with location.
    assert!(
        s.unsupported
            .iter()
            .any(|u| u.keyword == "contentEncoding" && u.path == "/properties/weird")
    );
    assert!(
        s.unsupported
            .iter()
            .any(|u| u.keyword == "format" && u.path == "/properties/email")
    );
    // Remote ref denied, not fetched.
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "REF_REMOTE_DENIED" && d.severity == Severity::Error)
    );
    assert!(matches!(field(&t, "remote").ty, Ty::Opaque { .. }));
    // Binary float number without scale is opaque.
    assert!(matches!(field(&t, "ratio").ty, Ty::Opaque { .. }));
}

#[test]
fn approved_remote_ref_is_pinned_by_digest() {
    let ext = r#"{"defs": {"X": {"type": "integer", "maximum": 5}}}"#;
    let mut o = opts();
    o.approved_refs.insert(
        "https://evil.example/schema.json".into(),
        (
            contractlens_core::digest::sha256(ext.as_bytes()),
            ext.into(),
        ),
    );
    let s = import("order", JS, Format::JsonSchema, &o).unwrap();
    assert!(!s.diagnostics.iter().any(|d| d.code == "REF_REMOTE_DENIED"));
    let t = s.resolve_entity(Some("Order")).unwrap();
    assert!(matches!(
        field(&t, "remote").ty,
        Ty::Int { max: Some(5), .. }
    ));
    // Wrong digest is rejected.
    o.approved_refs.insert(
        "https://evil.example/schema.json".into(),
        ("sha256:00".into(), ext.into()),
    );
    let s = import("order", JS, Format::JsonSchema, &o).unwrap();
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "REF_DIGEST_MISMATCH")
    );
    // Import is deterministic.
    assert_eq!(
        import("order", JS, Format::JsonSchema, &opts())
            .unwrap()
            .digest(),
        import("order", JS, Format::JsonSchema, &opts())
            .unwrap()
            .digest()
    );
}

#[test]
fn openapi_30_nullable_and_components() {
    let y = "openapi: 3.0.3\ninfo: {title: t, version: '1'}\npaths:\n  /orders:\n    post:\n      operationId: createOrder\n      requestBody:\n        content:\n          application/json:\n            schema: {type: object, properties: {qty: {type: integer, format: int32}}}\n      responses: {}\ncomponents:\n  schemas:\n    Order:\n      type: object\n      required: [id]\n      properties:\n        id: {type: string}\n        cents: {type: integer, nullable: true, minimum: 0}\n";
    let s = import("api", y, Format::OpenApi, &opts()).unwrap();
    let t = s.resolve_entity(Some("Order")).unwrap();
    assert!(field(&t, "cents").nullable);
    assert!(s.entities.contains_key("createOrder_request"));
    assert!(import("api", "openapi: 2.0\n", Format::OpenApi, &opts()).is_err());
}

#[test]
fn graphql_lists_nullability_and_recursion() {
    let sdl = r#"
        "An order"
        type Order {
          id: ID!
          status: Status!
          serials: [String!]!
          tags: [String]
          parent: Order
          price: Float
        }
        enum Status { PENDING SHIPPED }
        scalar Money
    "#;
    let s = import("g", sdl, Format::Graphql, &opts()).unwrap();
    let t = s.resolve_entity(Some("Order")).unwrap();
    assert!(matches!(field(&t, "id").ty, Ty::Identifier { .. }) && !field(&t, "id").nullable);
    assert!(matches!(field(&t, "status").ty, Ty::Enum { .. }));
    assert!(matches!(field(&t, "serials").ty, Ty::Vector { .. }) && !field(&t, "serials").nullable);
    assert!(
        matches!(&field(&t, "tags").ty, Ty::Vector { item, .. } if matches!(**item, Ty::Nullable { .. }))
    );
    assert!(
        matches!(&field(&t, "parent").ty, Ty::Opaque { reason } if reason.contains("recursive"))
    );
    assert!(matches!(field(&t, "price").ty, Ty::Opaque { .. }));
    assert!(s.diagnostics.iter().any(|d| d.code == "SCHEMA_REF"));
    assert!(import("g", "type X { a: Int", Format::Graphql, &opts()).is_err());
}

#[test]
fn ddl_constraints_without_execution() {
    let sql = r#"
        CREATE TYPE order_status AS ENUM ('pending', 'shipped');
        CREATE TABLE IF NOT EXISTS public.orders (
          id varchar(20) PRIMARY KEY,
          amount numeric(15,3) NOT NULL CHECK (amount >= 0),
          status order_status NOT NULL,
          channel text CHECK (channel IN ('web', 'shop')),
          qty integer CHECK (qty BETWEEN 1 AND 10),
          created timestamp,
          weird integer CHECK (weird % 2 = 0)
        );
        DROP TABLE users; -- never executed
        INSERT INTO orders VALUES ('x'); SELECT pg_sleep(100);
    "#;
    let s = import("db", sql, Format::SqlDdl, &opts()).unwrap();
    let t = s.resolve_entity(Some("orders")).unwrap();
    assert!(!field(&t, "id").nullable && field(&t, "id").annotations.identity);
    assert!(
        matches!(&field(&t, "amount").ty, Ty::Decimal { precision: 15, scale: 3, min: Some(m), .. } if m == "0")
    );
    assert!(matches!(&field(&t, "status").ty, Ty::Enum { values } if values.len() == 2));
    assert!(
        matches!(&field(&t, "channel").ty, Ty::Enum { values } if values == &vec!["shop".to_string(), "web".to_string()])
    );
    assert!(matches!(
        field(&t, "qty").ty,
        Ty::Int {
            min: Some(1),
            max: Some(10)
        }
    ));
    assert!(matches!(field(&t, "created").ty, Ty::Opaque { .. }));
    assert!(s.unsupported.iter().any(|u| u.keyword == "CHECK"));
    assert_eq!(
        s.diagnostics
            .iter()
            .filter(|d| d.code == "SQL_STATEMENT_IGNORED")
            .count(),
        3
    );
}

#[test]
fn odata_and_csv_profiles() {
    let xml = r#"<?xml version="1.0"?>
<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx">
 <edmx:DataServices><Schema Namespace="ERP" xmlns="http://docs.oasis-open.org/odata/ns/edm">
  <EnumType Name="Status"><Member Name="Pending"/><Member Name="Shipped"/></EnumType>
  <EntityType Name="Order">
   <Key><PropertyRef Name="Ref_Key"/></Key>
   <Property Name="Ref_Key" Type="Edm.Guid" Nullable="false"/>
   <Property Name="Amount" Type="Edm.Decimal" Precision="15" Scale="3" Nullable="false"/>
   <Property Name="Status" Type="ERP.Status"/>
   <Property Name="Weight" Type="Edm.Double"/>
   <NavigationProperty Name="Customer" Type="ERP.Customer"/>
  </EntityType>
 </Schema></edmx:DataServices></edmx:Edmx>"#;
    let s = import("odata", xml, Format::Odata, &opts()).unwrap();
    let t = s.resolve_entity(Some("Order")).unwrap();
    assert!(field(&t, "Ref_Key").annotations.identity);
    assert!(matches!(
        field(&t, "Amount").ty,
        Ty::Decimal { scale: 3, .. }
    ));
    assert!(matches!(field(&t, "Status").ty, Ty::Enum { .. }));
    assert!(matches!(field(&t, "Weight").ty, Ty::Opaque { .. }));
    assert!(
        s.unsupported
            .iter()
            .any(|u| u.keyword == "NavigationProperty")
    );
    let dtd = "<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY a \"b\">]><edmx:Edmx Version=\"4.0\"/>";
    assert_eq!(
        import("o", dtd, Format::Odata, &opts()).unwrap_err()[0].code,
        "XML_DTD"
    );

    let csv = "id:id,amount:decimal(12,2),qty:int?,status:enum(new|done)\n007,1.50,,new\n";
    let s = import("c", csv, Format::Csv, &opts()).unwrap();
    let t = s.resolve_entity(None).unwrap();
    assert!(field(&t, "qty").nullable);
    assert!(matches!(
        field(&t, "amount").ty,
        Ty::Decimal { scale: 2, .. }
    ));
    // Untyped header without explicit inference is rejected; with inference it is a hypothesis.
    let raw = "id;amount\n007;1,50\n008;2,75\n";
    assert_eq!(
        import("c", raw, Format::Csv, &opts()).unwrap_err()[0].code,
        "CSV_UNTYPED"
    );
    let mut o = opts();
    o.csv_infer = true;
    let s = import("c", raw, Format::Csv, &o).unwrap();
    let t = s.resolve_entity(None).unwrap();
    assert!(
        matches!(field(&t, "id").ty, Ty::String { .. }),
        "leading zeros stay strings"
    );
    assert!(matches!(&field(&t, "amount").ty, Ty::Opaque { reason } if reason.contains("culture")));
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "CSV_INFERRED_HYPOTHESIS")
    );
}

#[test]
fn drift_detects_enum_and_scale_changes() {
    let a = import("v1", JS, Format::JsonSchema, &opts()).unwrap();
    let b_text = JS
        .replace("\"shipped\"]", "\"shipped\", \"returned\"]")
        .replace("0.001", "0.01");
    let b = import("v2", &b_text, Format::JsonSchema, &opts()).unwrap();
    let d = drift::diff(&a, &b);
    assert!(
        d.changes
            .iter()
            .any(|c| c.kind == "enum_values_added" && c.path == "status")
    );
    assert!(
        d.changes
            .iter()
            .any(|c| c.kind == "decimal_scale_changed" && c.impact == drift::Impact::Breaking)
    );
    assert!(drift::diff(&a, &a).changes.is_empty());
}

#[test]
fn limits_are_enforced() {
    let mut o = opts();
    o.limits.max_bytes = 10;
    assert_eq!(
        import("x", JS, Format::JsonSchema, &o).unwrap_err()[0].code,
        "LIMIT_BYTES"
    );
    let mut o = opts();
    o.limits.max_nodes = 5;
    assert_eq!(
        import("x", JS, Format::JsonSchema, &o).unwrap_err()[0].code,
        "LIMIT_NODES"
    );
}
