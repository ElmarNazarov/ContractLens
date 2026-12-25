# Decisions: Schema import and drift

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## D-002-01: When a union is imported as a tagged union (CL-FR-03, CL-FR-04, CL-FR-07)

- JSON Schema and OpenAPI `oneOf`/`anyOf`: every branch (inline, or a local `$ref`) is a plain
  object schema, and one property is required, not nullable and limited to constant strings that
  no other branch accepts. Then at most one branch can match, `oneOf` and `anyOf` mean the same,
  and the property is the discriminator. A branch with several constants gives several tags. A
  `null` branch makes the value nullable.
- An OpenAPI `discriminator` picks the property. If the property is a plain string, the tags are
  the keys of `mapping` for that branch, or else the schema name. The resulting set is closed: a
  value with another tag is refused by the runtime guard.
- Anything else stays opaque, with the `UNION_NOT_TAGGED` warning that says why and the retained
  `oneOf`/`anyOf` constraint: no or several possible discriminators, optional or shared tags, a
  mapping that disagrees with the constants or names something that is not a branch, branches
  with combinators, recursive branches, an annotated discriminator property.
- A GraphQL union of object types has the discriminator `__typename` and the type names as tags
  (`extend union` included). Clients must select `__typename`; a payload without it is refused.
- Drift inside a case is reported at the path of the union, with the case in the details.

## D-002-02: Patterns (CL-FR-03)

A JSON Schema `pattern` matches anywhere in the string; the IR pattern matches the whole string.
A pattern that is anchored on both sides is kept as written, any other is wrapped. A pattern
outside the certified regex subset is retained as an unsupported constraint, for identifiers too.

## D-002-03: Nullable items, timestamp profiles and charsets (CL-FR-03, CL-FR-04, CL-FR-05, CL-FR-06, CL-FR-07)

- JSON Schema and OpenAPI: items are nullable when the keywords of the item schema, or of the local
  definition it refers to, accept `null` (D-002-04). When that is not known, the items stay opaque and
  the constraint is retained.
- GraphQL: a list element without `!` is a nullable item. OData v4: `Nullable="true"` on a collection
  is about its items; without the attribute a client cannot assume a default, so the collection stays
  opaque and the constraint is retained.
- In GraphQL and OData a list with nullable items of an opaque or recursive type stays one opaque
  field. The runtime skips an opaque field but refuses every item of a list of opaque items.
- PostgreSQL arrays stay opaque: their dimensions are not enforced.
- `timestamptz(p)`, `timestamp(p) with time zone` (0 to 6) and the `Precision` of
  `Edm.DateTimeOffset` (0 to 9) limit the fraction digits of the timestamp. Any other value is retained.
  A default that the document does not write is not applied.
- A `pattern` that is exactly `^`, one character class with an optional quantifier, and `$` is a
  charset with length bounds, intersected with `minLength` and `maxLength`. The two forms accept the
  same strings. On a target both are UNKNOWN; on a source the encoding ignores the class in both forms
  but uses the length bounds, so no proof is lost. The pattern is kept when the bounds exclude each
  other, and for identifiers, which have no charset.
- OData `Unicode="false"` and SQL character sets stay retained constraints.
- Drift reports a change of item nullability as `nullable_changed` at the path of the items.

## D-002-04: Whether a JSON Schema or OpenAPI field accepts null (CL-FR-03, CL-T-03)

- Every keyword has to accept `null`: `type` (with `nullable` in OpenAPI 3.0), `enum`, `const`, `not`, `allOf`,
  `oneOf`, `anyOf`, and the definition behind `$ref`, also through a chain or an approved remote document.
  `type: [string, "null"]` with an `enum` that has no `null` refuses it, and so does a `oneOf` with two branches
  that accept it. In OpenAPI 3.0 `nullable: true` does not add `null` to an `enum` or to a union (OAS 3.0.3).
- When that is not known, the field is nullable and a constraint is retained: the source domain is not
  narrowed and target validity stays unknown. This applies to `if`, to a `not` that is not only about null, to
  keywords next to `$ref` that would change the answer (dialects differ on whether they count), and to
  `const` in OpenAPI 3.0, which does not define it.
- A schema with `properties` and no `type` is read as an object. It accepts `null` as well, so a field or an
  item with such a schema is nullable. It also accepts other values that are not objects: they are not
  modeled, the import warns (`SCHEMA_TYPE_ASSUMED`), and the runtime refuses them.
- A mapping is about records. When the schema of a whole record accepts `null`, the import warns
  (`SCHEMA_RECORD_NULLABLE`); the runtime refuses null in place of the record.
- Both warnings about a source schema are listed as assumptions in the report. They do not concern a target,
  which only accepts more.
