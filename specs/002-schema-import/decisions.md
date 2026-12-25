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
  definition it refers to, accept `null`. When they contradict each other (`type: [string, "null"]`
  with an `enum` that has no `null`), the items stay opaque and the constraint is retained.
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
