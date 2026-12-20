import { describe, expect, test } from "vitest";
import { parse } from "../../lib/json";
import { flaggedPaths, schemaTree, visible } from "../../lib/schemaTree";

// Shaped like an imported JSON Schema revision (crates/core/src/schema.rs).
const ir = parse(`{
  "kind": "contractlens.schema-ir/v1", "name": "erp", "format": "jsonschema", "sourceDigest": "sha256:x",
  "entities": {"Order": {"kind": "record", "closed": true, "fields": [
    {"name": "id", "type": {"kind": "int", "min": -9223372036854775808, "max": 9223372036854775807}, "required": true, "nullable": false,
     "source": {"pointer": "/properties/id"}},
    {"name": "amount", "type": {"kind": "decimal", "precision": 18, "scale": 2, "min": "0.10", "max": "99999.99"}, "required": true, "nullable": false,
     "annotations": {"unit": "currency"}, "source": {"pointer": "/properties/amount"}},
    {"name": "status", "type": {"kind": "enum", "values": ["pending", "reserved"]}, "required": false, "nullable": true, "default": "pending",
     "source": {"pointer": "/properties/status"}},
    {"name": "email", "type": {"kind": "string", "maxLen": 200}, "required": false, "nullable": false,
     "annotations": {"pii": true}, "source": {"pointer": "/properties/email"}},
    {"name": "blob", "type": {"kind": "opaque", "reason": "oneOf is not modeled"}, "required": false, "nullable": false,
     "source": {"pointer": "/properties/blob"}},
    {"name": "tags", "type": {"kind": "vector", "item": {"kind": "string"}, "maxLen": 3, "unique": true}, "required": false, "nullable": false,
     "source": {"pointer": "/properties/tags"}}
  ]}},
  "unsupported": [
    {"path": "/properties/email", "keyword": "format", "value": "idn-email", "reason": "keyword not modeled; retained"},
    {"path": "/properties/tags/items", "keyword": "contains", "value": {}, "reason": "keyword not modeled; retained"},
    {"path": "/allOf", "keyword": "allOf", "value": [], "reason": "keyword not modeled; retained"}
  ],
  "diagnostics": []
}`);

const chips = (n: { chips: { key: string; vars?: Record<string, string> }[] }) => n.chips.map((c) => (c.vars ? `${c.key}=${Object.values(c.vars).join("/")}` : c.key));

describe("schema tree", () => {
  const { roots, unattached } = schemaTree(ir as never);
  const order = roots[0];
  const field = (name: string) => order.children.find((c) => c.label === name)!;

  test("i64 bounds are exact, not rounded through a float", () => {
    expect(chips(field("id"))).toEqual(["chip.required", "chip.min=-9223372036854775808", "chip.max=9223372036854775807"]);
  });

  test("decimal precision, scale and bounds are shown verbatim", () => {
    const a = field("amount");
    expect(a.typeKey).toBe("ty.decimal");
    expect(a.typeVars).toEqual({ p: "18", s: "2" });
    expect(chips(a)).toContain("chip.min=0.10");
    expect(chips(a)).toContain("chip.max=99999.99");
    expect(chips(a)).toContain("chip.unit=currency");
  });

  test("enum values, optional, nullable and default", () => {
    expect(chips(field("status"))).toEqual(["chip.optional", "chip.nullable", 'chip.default="pending"', "chip.enum=pending, reserved"]);
  });

  test("pii annotation and the unsupported keyword at its field", () => {
    const e = field("email");
    expect(e.chips.find((c) => c.key === "chip.pii")?.tone).toBe("pii");
    expect(e.unsupported.map((u) => u.keyword)).toEqual(["format"]);
  });

  test("opaque types carry their reason", () => {
    expect(field("blob").opaque).toBe("oneOf is not modeled");
  });

  test("a constraint below a field attaches to the closest field; others stay at schema level", () => {
    expect(field("tags").unsupported.map((u) => u.keyword)).toEqual(["contains"]);
    expect(unattached.map((u) => u.keyword)).toEqual(["allOf"]);
  });

  test("record and vector chips", () => {
    expect(chips(order)).toEqual(["chip.closed"]);
    expect(chips(field("tags"))).toEqual(["chip.optional", "chip.maxLen=3", "chip.unique"]);
    expect(field("tags").children[0].typeKey).toBe("ty.string");
  });

  test("visible nodes follow the expanded set; flagged paths open the way to unsupported fields", () => {
    expect(visible(roots, new Set()).map((v) => v.node.id)).toEqual(["Order"]);
    expect(visible(roots, new Set(["Order"])).length).toBe(7);
    const f = flaggedPaths(roots);
    expect([...f].sort()).toEqual(["Order", "Order/blob", "Order/email", "Order/tags"]);
  });

  test("SQL-style pointers attach by table.column", () => {
    const t = schemaTree({
      entities: { orders: { kind: "record", fields: [{ name: "id", type: { kind: "int" }, required: true, nullable: false, source: { pointer: "orders.id", line: 3 } }] } },
      unsupported: [{ path: "orders.id", keyword: "CHECK", reason: "not modeled" }, { path: "orders", keyword: "table constraint", reason: "x" }],
    });
    expect(t.roots[0].children[0].unsupported.map((u) => u.keyword)).toEqual(["CHECK"]);
    expect(t.roots[0].unsupported.map((u) => u.keyword)).toEqual(["table constraint"]);
    expect(t.roots[0].children[0].source?.line).toBe(3);
  });
});

describe("unions and nullable items", () => {
  const u = { entities: { E: { kind: "record", closed: true, fields: [
    { name: "pay", required: true, type: { kind: "tagged_union", discriminator: "kind", cases: [
      { tag: "card", type: { kind: "record", closed: true, fields: [{ name: "last4", required: true, type: { kind: "string" } }] } },
      { tag: "cash", type: { kind: "record", closed: true, fields: [] } }] } },
    { name: "notes", required: true, type: { kind: "vector", item: { kind: "nullable", of: { kind: "int", min: 0 } } } },
  ] } } };

  test("every case is a branch with its own fields, and a nullable item keeps its type", () => {
    const [pay, notes] = schemaTree(u as never).roots[0].children;
    expect([pay.typeKey, pay.typeVars]).toEqual(["ty.tagged_union", { v: "kind" }]);
    expect(pay.children.map((c) => c.label)).toEqual(["kind = card", "kind = cash"]);
    expect(pay.children[0].children.map((c) => c.label)).toEqual(["last4"]);
    expect(notes.children[0].typeKey).toBe("ty.int");
    expect(chips(notes.children[0])).toEqual(["chip.min=0", "chip.nullable"]);
  });
});
