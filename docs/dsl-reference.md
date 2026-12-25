# Mapping DSL reference

A mapping is one YAML or JSON document that says how to build a target record from a source record.
It is data, not code: there is no shell, network, clock, randomness, recursion or unbounded loop.
This page lists every part of the document, every operation, what can fail, and what the verifier
can prove. For a guided start, read [Your first mapping](guides/first-mapping.md).

Contents: [document](#the-document) · [types](#types) · [missing and null](#missing-and-null) ·
[operations](#operations) · [modes](#modes) · [preserve](#preserved-fields) ·
[domain rules](#domain-rules) · [loss policy](#loss-policy) · [complements](#complements) ·
[provable or UNKNOWN](#provable-or-unknown) · [limits](#limits) · [errors](#errors) ·
[newer features](#newer-features)

## The document

```yaml
apiVersion: contractlens.io/v1
name: order-to-invoice
source: erp#Order
target: accounting#Invoice
mode: preserve_selected
preserve: [order_id]
mapping:
  order_ref: {op: field, path: order_id}
  total_cents: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}
```

| Key | Required | Meaning |
|---|---|---|
| `apiVersion` | yes | always `contractlens.io/v1` |
| `name`, `description` | no | labels |
| `source`, `target` | yes | a schema: `name`, `name#Entity`, or `{schema, entity, format}`. The name is a schema of the project file or a file path |
| `mode` | yes | `preserve_selected`, `bijective`, `lens` or `explicit_loss`; see [modes](#modes) |
| `mapping` | yes | one expression per top-level target field |
| `preserve` | no | source fields whose value must stay recoverable; see [preserved fields](#preserved-fields) |
| `domain`, `targetDomain` | no | approved restrictions of the source or target; see [domain rules](#domain-rules) |
| `inverse` | no | one expression per top-level source field, reading the target; `bijective` and `lens` only |
| `complement` | lens only | source fields kept aside; see [complements](#complements) |
| `lossPolicy` | no | allowed and prohibited losses and who reviewed them; see [loss policy](#loss-policy) |

Unknown keys and unknown operations are errors. The YAML accepted is a restricted subset: no
anchors, aliases, tags, duplicate keys or multiple documents. A number with a leading zero, such as
`007`, is read as a string. The JSON form of the document is canonical and its digest identifies the
mapping.

**Paths** are dotted field names: `customer.address.city`. A path selects record fields only; it
cannot index a list. An empty path or segment is an error.

**Target fields.** Keys of `mapping` are top-level target fields. Build nested values with `record`.
Every required target field needs an expression, and a schema default is never applied for you. A key
the target does not have is an error.

## Types

Importers turn schemas into these types.

| Type | JSON value | Notes |
|---|---|---|
| `bool` | `true`, `false` | |
| `int` | `42` | signed 64-bit, optional `min`, `max` |
| `decimal` | `12.34` or `"12.34"` | exact scaled integer with `precision` and `scale`; never a float |
| `enum` | `"paid"` | a closed set of strings |
| `string` | `"text"` | optional length bounds, `pattern`, `charset`, `format` |
| `identifier` | `"007"` | exact string with an optional `namespace`; leading zeros matter |
| `timestamp` | `"2024-05-01T10:00:00Z"` | RFC 3339 with an offset, optional limit on fraction digits |
| `date` | `"2024-05-01"` | |
| `record` | `{...}` | open or closed; a closed record rejects undeclared fields |
| `vector` | `[...]` | ordered, optional length bounds and uniqueness; items may be nullable |
| `opaque` | anything | a construct the importer could not model; reading it is an error |

Units, dimensions and currencies are annotations of numeric fields, checked by the type checker; see
[ADR-0005](adr/0005-unit-value.md).

**Assigning** an expression to a field never converts silently. These widenings are allowed:

- `int` to `decimal`, and `decimal` to a `decimal` of the same or a larger scale;
- `enum`, `identifier`, `timestamp` or `date` to `string`, and `enum` to `identifier`;
- `enum` to an `enum` that contains all its values.

Everything else needs an explicit operation. `string` to `enum`, `identifier`, `timestamp` or
`date`, and one identifier namespace to another, need `cast_exact`. Range and length limits of the
target are not checked here: they become the `target_validity` obligation.

## Missing and null

A field that is absent (missing) and a field whose value is `null` are two different values. An
optional field may be missing, a nullable field may be null.

Operations treat absent operands in one of three ways:

| Behaviour | Operations |
|---|---|
| **Passes it on**: a missing operand gives missing, null gives null | `get`, `map_enum`, `neg`, `exact_minor_units`, `from_minor_units`, `rescale`, `scale_ratio`, `cast_exact`, `parse_int`, `to_string`, `ts_date`, `len`, `index`, `split`, and the list operand of `vmap`, `filter`, `fold` |
| **Fails** with `E_MISSING` or `E_NULL` | `add`, `sub`, `mul`, `lt`, `le`, `gt`, `ge`, `and`, `or`, `not`, `concat`, the condition of `if`, items of `vector`, and the results of a `vmap`, `filter` or `fold` body |
| **Accepts it** | `eq`, `ne`, `is_missing`, `is_null`, `is_present`, `coalesce`, `record` |

Where an operation may fail, the checker warns with `TYPE_OPERAND_MAY_BE_ABSENT`, and the `totality`
obligation then decides whether a legal input can trigger it. A missing result leaves the target
field out.

## Operations

An expression is an object with `op` and the keys of that operation. Examples show an expression and
its result for this input:

```json
{"id": "A7", "qty": 3, "price": 10.50, "weight": 1.250, "state": "new", "note": null,
 "at": "2024-05-01T23:30:00-02:00", "code": "EU-DE", "num": "42",
 "ship": {"city": "Oslo"}, "tags": ["b", "a"], "sizes": [2, 5, 4]}
```

`price` is a decimal with scale 2 and `weight` with scale 3; `state` is the enum `new, paid`; `note`
is a nullable string; `nick` is an optional string the input does not have.

### Read and build

| Operation | Type | Example | Result |
|---|---|---|---|
| `field`: `path` | type of the field | `{op: field, path: ship.city}` | `"Oslo"` |
| `get`: `value`, `path` | field of a record expression | `{op: get, value: {op: field, path: ship}, path: city}` | `"Oslo"` |
| `lit`: `value`, optional `type` | type of the literal | `{op: lit, value: EUR}` | `"EUR"` |
| `record`: `fields` | closed record | `{op: record, fields: {c: {op: field, path: ship.city}}}` | `{"c": "Oslo"}` |
| `vector`: `items` | list of that exact length | `{op: vector, items: [{op: lit, value: 1}, {op: field, path: qty}]}` | `[1, 3]` |

`lit` accepts null, booleans, numbers and strings. `type` is one of `int`, `decimal`, `bool`,
`enum`, `string`, `date`, `timestamp`. A string literal without a type is a one-value enum, so it
fits both enum and string fields. Write an exact decimal as `{op: lit, type: decimal, value: '2.50'}`.
A string literal cannot be given the type `identifier`.

`vector` items must share a common type. `complement`, `item` and `acc` also read values; they are
described in [complements](#complements) and [lists](#lists).

### Choose

| Operation | Type | Example | Result |
|---|---|---|---|
| `map_enum`: `value`, `cases`, optional `default` | enum of the outputs | `{op: map_enum, value: {op: field, path: state}, cases: {new: open, paid: done}}` | `"open"` |
| `if`: `cond`, `then`, `else` | common type of both branches | `{op: if, cond: {op: gt, a: {op: field, path: qty}, b: {op: lit, value: 2}}, then: {op: lit, value: bulk}, else: {op: lit, value: single}}` | `"bulk"` |
| `coalesce`: `value`, `on_missing`, `on_null` | common type | `{op: coalesce, value: {op: field, path: note}, on_null: {op: lit, value: none}}` | `"none"` |

- `map_enum` must cover every value of the source enum or have a `default`
  (`TYPE_NON_EXHAUSTIVE`). Over a plain string the `default` is mandatory. A case that is not a
  source value is an error.
- `if` and `coalesce` evaluate only the branch they need. `otherwise` is an alias of `else`.
- `coalesce` replaces only what you name. With `on_null` alone, a missing value stays missing.
  Mapping missing and null to the same value is a collision if the field is preserved.

### Compare and combine

| Operation | Type | Example | Result |
|---|---|---|---|
| `eq`, `ne`: `a`, `b` | bool | `{op: eq, a: {op: field, path: price}, b: {op: lit, value: 10.5}}` | `true` |
| `lt`, `le`, `gt`, `ge`: `a`, `b` | bool, numbers only | `{op: le, a: {op: field, path: qty}, b: {op: lit, value: 3}}` | `true` |
| `and`, `or`: `args` | bool | `{op: and, args: [{op: lit, value: true}, {op: is_null, value: {op: field, path: note}}]}` | `true` |
| `not`: `value` | bool | `{op: not, value: {op: lit, value: true}}` | `false` |
| `is_missing`: `value` | bool | `{op: is_missing, value: {op: field, path: nick}}` | `true` |
| `is_null`: `value` | bool | `{op: is_null, value: {op: field, path: nick}}` | `false` |
| `is_present`: `value` | bool, neither missing nor null | `{op: is_present, value: {op: field, path: note}}` | `false` |

- `eq` and `ne` never fail. Missing equals missing, null equals null, missing does not equal null.
  Numbers compare by value, so `1.5` equals `1.50`. Both sides must be numbers, strings or booleans,
  or one side the literal null; records and lists cannot be compared.
- Timestamps compare as text. The same instant written with two offsets is not equal.
- `and` and `or` need at least one argument and stop at the first deciding one.

### Numbers

| Operation | Type | Example | Result |
|---|---|---|---|
| `add`, `sub`: `a`, `b` | int, or decimal at the larger scale | `{op: add, a: {op: field, path: qty}, b: {op: lit, value: 1}}` | `4` |
| `mul`: `a`, `b` | int, or decimal at the sum of scales | `{op: mul, a: {op: field, path: qty}, b: {op: lit, value: 2}}` | `6` |
| `neg`: `value` | same kind | `{op: neg, value: {op: field, path: qty}}` | `-3` |
| `exact_minor_units`: `value`, `scale` | int | `{op: exact_minor_units, value: {op: field, path: price}, scale: 2}` | `1050` |
| `from_minor_units`: `value`, `scale` | decimal, from an int | `{op: from_minor_units, value: {op: field, path: qty}, scale: 2}` | `0.03` |
| `rescale`: `value`, `scale`, `rounding` | decimal at `scale` | `{op: rescale, value: {op: field, path: weight}, scale: 1, rounding: half_even}` | `1.2` |
| `scale_ratio`: `value`, `numer`, `denom`, `scale`, `rounding` | decimal at `scale` | `{op: scale_ratio, value: {op: field, path: weight}, numer: 1000, denom: 1, scale: 0, rounding: exact}` | `1250` |

- Every result must fit a signed 64-bit integer at its scale, otherwise `E_OVERFLOW`.
- `exact_minor_units` never rounds. A value with more fraction digits than `scale` is `E_INEXACT`.
- `rounding` has no default: `exact` (fail with `E_INEXACT` instead of rounding), `half_even`,
  `half_up` (ties away from zero), `half_down` (ties toward zero), `down` (toward zero), `up` (away
  from zero), `floor`, `ceiling`.
- `scale_ratio` computes `value * numer / denom`. `denom` must be positive.
- There is no division. Use `scale_ratio` with constant factors.

### Text and time

| Operation | Type | Example | Result |
|---|---|---|---|
| `concat`: `parts` | string | `{op: concat, parts: [{op: field, path: id}, {op: lit, value: '!'}]}` | `"A7!"` |
| `split`: `value`, `sep`, `max_parts` | list of strings | `{op: split, value: {op: field, path: code}, sep: '-', max_parts: 2}` | `["EU", "DE"]` |
| `parse_int`: `value` | int | `{op: parse_int, value: {op: field, path: num}}` | `42` |
| `to_string`: `value` | string, from a scalar | `{op: to_string, value: {op: field, path: price}}` | `"10.50"` |
| `ts_date`: `value` | UTC calendar date | `{op: ts_date, value: {op: field, path: at}}` | `"2024-05-02"` |
| `cast_exact`: `value`, `to` | the type `to` | `{op: cast_exact, value: {op: field, path: num}, to: {kind: identifier, namespace: erp}}` | `"42"` |

- `split` takes a non-empty literal separator, not a regular expression. More than `max_parts`
  parts is `E_SPLIT`.
- `parse_int` accepts an optional `-` and up to 19 digits; anything else is `E_PARSE`.
- `cast_exact` converts between numbers or between string-like types, never from one group to the
  other. The value must be valid for `to` without rounding or truncation, otherwise `E_CAST`. `to` is
  a type object such as `{kind: int, min: 0}`, `{kind: decimal, precision: 12, scale: 2}`,
  `{kind: enum, values: [a, b]}`, `{kind: string, maxLen: 20}`, `{kind: date}`.

### Lists

| Operation | Type | Example | Result |
|---|---|---|---|
| `len`: `value` | int | `{op: len, value: {op: field, path: tags}}` | `2` |
| `index`: `value`, `index` | item type, counted from 0 | `{op: index, value: {op: field, path: tags}, index: 0}` | `"b"` |
| `vmap`: `value`, `body` | list of the same length | `{op: vmap, value: {op: field, path: sizes}, body: {op: add, a: {op: item}, b: {op: lit, value: 1}}}` | `[3, 6, 5]` |
| `filter`: `value`, `pred`, `loss` | list, possibly shorter | `{op: filter, value: {op: field, path: sizes}, pred: {op: gt, a: {op: item}, b: {op: lit, value: 3}}, loss: small sizes are dropped}` | `[5, 4]` |
| `fold`: `value`, `init`, `body`, `loss` | type of `init` | `{op: fold, value: {op: field, path: sizes}, init: {op: lit, value: 0}, body: {op: add, a: {op: acc}, b: {op: item}}, loss: only the sum is kept}` | `11` |

- `item` is the current element inside `vmap`, `filter` and `fold`. `acc` is the running value inside
  a `fold` body. In nested bodies both refer to the innermost one.
- An `index` past the end is `E_INDEX`. Taking one item drops the others, which is a collision if the
  list is preserved.
- `filter` and `fold` lose information, so `loss` must say what (`DSL_LOSS_UNDECLARED`). The text is
  recorded in the report as an assumption.
- A `fold` body must fit the type of `init`: start a decimal sum with a decimal of the right scale.

## Modes

The mode decides which laws the verifier checks, in addition to `domain_sat`, `totality` and
`target_validity`. [What a proof covers](proof-scope.md#obligations) defines each obligation.

| Mode | Use it when | Checked |
|---|---|---|
| `preserve_selected` | the mapping is one way and some fields must survive | a collision check for every `preserve` entry and every prohibited loss |
| `bijective` | nothing may be lost and you need the way back | a collision check for every source field, both round trips, and that the inverse is total |
| `lens` | the target is a partial view that can be edited and written back | the two lens laws (get-put and put-get) and that put is total |
| `explicit_loss` | you want to list what is lost | a collision check for every top-level source field not listed in `lossPolicy.allow` |

A **collision** is two legal inputs that differ in a preserved field and give the same output.

Things to know:

- `preserve` entries and prohibited losses are checked in every mode, not only in `preserve_selected`.
- `preserve_selected` with an empty `preserve` list warns `POLICY_NOTHING_PRESERVED`: nothing about
  information loss is claimed.
- A collision check proves that a value can be recovered, not that it is stored where you expect. A
  mapping that swaps two fields still passes it.
- `bijective` and `lens` need closed records on both sides (`POLICY_OPEN_RECORD`). Close them in the
  schema or with the domain rule `closed: true`.
- `inverse` is optional. Without it the compiler builds one from copies, `record`, one-to-one
  `map_enum` without a default, `exact_minor_units`, `from_minor_units`, a `rescale` to the same or a
  larger scale, `neg`, and adding or subtracting a literal. For anything else it warns
  `INVERSE_UNAVAILABLE` and the round trips are UNKNOWN. It never guesses.
- An `inverse` in another mode, or a `complement` outside `lens`, is an error.

## Preserved fields

```yaml
preserve:
  - order_id
  - {path: status, equiv: [[pending, reserved]], rationale: accounting treats both as open}
  - {path: weight, tolerance: '0.05'}
lossPolicy: {reviewer: finance-integration-owner}
```

- `equiv` lists classes of enum values that count as equal. A value may be in one class only.
- `tolerance` is the largest absolute difference that counts as equal, as a quoted decimal on a
  numeric field.

Both weaken the claim. They are recorded as assumptions in every report, and a missing reviewer is a
warning (`POLICY_REVIEWER_MISSING`).

## Domain rules

A domain rule narrows the legal inputs (`domain`) or outputs (`targetDomain`). The compiled adapter
enforces the same rule, so a proof never covers less than the adapter accepts.

```yaml
domain:
  $: {closed: true}
  price: {min: '0', max: '999999.99', maxFractionDigits: 2}
  tags: {maxItems: 8}
```

| Key | Applies to |
|---|---|
| `min`, `max` (quoted numbers, inclusive) | int, decimal |
| `maxFractionDigits` | decimal |
| `decimalScale`, `minMinor`, `maxMinor` | decimal; bounds in minor units at that scale |
| `values` | enum, string, identifier |
| `maxLen` | string, identifier |
| `minItems`, `maxItems` | list |
| `closed` | record |
| `required`, `notNull` | any field |

The path `$` names the root record and takes only `closed`. A key that does not apply to the type is
`DOMAIN_INVALID`, never ignored. Rules only narrow: a bound wider than the schema's changes nothing.
Every rule is listed as an assumption.

## Loss policy

```yaml
mode: explicit_loss
lossPolicy:
  allow: [internal_note]
  prohibited: [status]
  severity: {internal_note: low}
  reviewer: sales-operations
  rationale: the portal must not see internal notes
```

| Key | Meaning |
|---|---|
| `allow` | source fields whose loss is accepted. `explicit_loss` stops checking these top-level fields |
| `prohibited` | source fields that must be preserved in every mode. They cannot be weakened by `equiv` or `tolerance` |
| `severity` | `low`, `medium`, `high` or `critical`, for a path in `allow` or `prohibited` |
| `complement` | `enabled` permits a lens complement; the default is `disabled` |
| `reviewer`, `rationale` | recorded in the report. They are text in the mapping, not an approval |

## Complements

A lens shows part of the source. The **complement** is the rest: values kept aside so that an edited
view can be written back.

```yaml
mode: lens
complement: {fields: [warehouse, internal_note], key: id, ttlSeconds: 86400}
lossPolicy: {complement: enabled}
inverse:
  id: {op: field, path: id}
  status: {op: field, path: status}
  warehouse: {op: complement, path: warehouse}
  internal_note: {op: complement, path: internal_note}
```

| Key | Meaning |
|---|---|
| `fields` | top-level source fields to keep |
| `key` | required: the source field that identifies the entity |
| `ttlSeconds` | how long a snapshot is valid. Without it the checker warns `COMPLEMENT_NO_TTL` |
| `allowSensitive` | required to keep a field annotated as personal data |

In the inverse, `{op: complement, path: ...}` reads a kept field; anywhere else it is an error. If you
omit the inverse, kept fields are restored from the complement automatically.

ContractLens does not store the snapshot: your application does. Writing back fails with an
`E_COMPLEMENT_*` error when the snapshot is absent, expired, changed, or belongs to another mapping
revision, version or entity. The [artifact ABI](guides/artifact-abi.md#lens-snapshots) lists the
checks. A full example is in [`examples/lens-complement`](../examples/lens-complement).

## Provable or UNKNOWN

`PROVED` is possible only inside the certified fragment. Outside it an obligation is `UNKNOWN`; the
mapping still runs, and random tests are reported separately.

| Construct | Verifier |
|---|---|
| `field`, `get`, `lit`, `record`, `vector`, `complement`, `item` | provable |
| `map_enum`, `if`, `coalesce`, all comparisons and boolean operations, presence tests | provable |
| `add`, `sub`, `neg`, `exact_minor_units`, `from_minor_units`, `rescale`, `scale_ratio` | provable |
| `mul` with a literal as one direct operand | provable |
| `mul` of two non-literal values | UNKNOWN |
| `cast_exact` to a number, bool, enum, or a string or identifier without pattern and format | provable |
| `cast_exact` to a timestamp or date, or to a string or identifier with a pattern or format | UNKNOWN |
| `len`, `index`, `vmap` | provable for lists up to the profile bound |
| `concat`, `split`, `parse_int`, `to_string`, `ts_date`, `filter`, `fold`, `acc` | UNKNOWN |
| a target string or identifier with a `pattern`, or a string with a `format` | `target_validity` is UNKNOWN |
| an opaque source or target part | obligations that depend on it are UNKNOWN |

An operation outside the fragment affects every obligation that has to evaluate it, which is usually
all of them except `domain_sat`. If you can, do text formatting outside the mapping.

Lists are unrolled to 8 items by default. A longer legal list makes the verdict `inconclusive` rather
than `verified`; add `maxItems` or raise the bound in the [proof profile](proof-scope.md#proof-profile-defaults).

## Limits

| Limit | Value |
|---|---|
| Mapping document | 10 MiB, 100 000 nodes, nesting depth 64 |
| Expressions | 1000 nodes per mapping (mapping and inverse together), nesting depth 128 |
| Resolved source or target type | 1000 type nodes each |
| Decimal scale and significant digits | 18 |
| Integers and scaled decimals | signed 64-bit |
| `split` parts | 1 to 1024 |
| Adapter memory, input included | 64 MiB; see the [artifact ABI](guides/artifact-abi.md#limits) |

Solver time, memory and list bounds belong to the proof profile and are listed in
[What a proof covers](proof-scope.md#proof-profile-defaults).

## Errors

Check errors stop the mapping before verification; each has a code, a path and usually a line.
Common ones:

| Code | Cause |
|---|---|
| `DSL_UNKNOWN_OP`, `DSL_UNKNOWN_FIELD`, `DSL_SHAPE`, `DSL_PATH` | the document does not follow the grammar |
| `TYPE_UNKNOWN_FIELD`, `TYPE_UNKNOWN_TARGET_FIELD` | a path or target field that the schema does not have |
| `TYPE_REQUIRED_UNASSIGNED` | a required target field has no expression |
| `TYPE_INCOMPATIBLE`, `TYPE_MISMATCH` | a value of the wrong type for its field or operation |
| `TYPE_NON_EXHAUSTIVE` | `map_enum` does not cover every value |
| `TYPE_OPAQUE`, `POLICY_OPAQUE_FIELD` | the mapping reads or promises to preserve an unsupported construct |
| `TYPE_UNIT_MISMATCH`, `TYPE_DIMENSION_MISMATCH`, `TYPE_CURRENCY_MISMATCH` | units or currencies are mixed |
| `LIMIT_EXPR_NODES`, `LIMIT_EXPR_DEPTH`, `LIMIT_TYPE_NODES` | a limit above is exceeded |

Runtime errors are typed and carry the location of the expression that raised them:

| Code | Raised by |
|---|---|
| `E_DOMAIN` | an input outside the source schema or a domain rule |
| `E_TARGET_INVALID` | an output that violates the target schema |
| `E_MISSING`, `E_NULL` | an absent operand where a value is needed |
| `E_INEXACT` | a conversion that would round |
| `E_OVERFLOW` | a result outside the 64-bit range |
| `E_CAST`, `E_PARSE`, `E_SPLIT`, `E_INDEX` | the operation of that name |
| `E_INVERSE_DOMAIN` | an inverse that produced an illegal source value |

## Newer features

These features are more recent than the rest of the page. If `contractlens check` answers
`DSL_UNKNOWN_OP` or `DSL_UNKNOWN_FIELD` for one of them, your version does not have it yet.

<!-- feature: relations-and-invariants -->

### Declared relations and invariants

A collision check proves that a value can be recovered. A **relation** also says where it must be. Add
`to` (a target path) to a `preserve` entry, and optionally `relation`:

```yaml
preserve:
  - {path: order_id, to: order_ref}
  - {path: amount, to: total_cents, relation: {minorUnits: 2}}
  - {path: status, to: state, relation: {enumMap: {pending: open, shipped: done}}}
```

| `relation` | The target value must be |
|---|---|
| `exact` (default with `to`) | equal to the source value |
| `{minorUnits: s}` | the source decimal in exact minor units at scale `s` |
| `{enumMap: {...}}` | the image of the source enum value; the map must be total |
| `equiv` | in the same class of this entry's `equiv`; both fields must be enums |

An **invariant** is any boolean expression over the source (`src.<path>`) and the output
(`out.<path>`):

```yaml
invariants:
  - name: net-not-above-gross
    expr: {op: le, a: {op: field, path: out.net}, b: {op: field, path: src.gross}}
    rationale: a discount never raises the price
```

Each becomes an obligation, `relation:<path>` or `invariant:<name>`. It holds only if the expression
evaluates to `true`: false, missing, null or an error is a violation. Operations outside the fragment
make it UNKNOWN. Invariant names are unique and contain no whitespace. Mistakes are reported as
`DSL_RELATION` and `DSL_INVARIANT`. Removing or changing a relation or invariant counts as weakening
the contract.

<!-- feature: tagged-unions -->

### Tagged unions and nullable items

A tagged union is an object whose discriminator property names one of a closed set of cases. Any other
tag is outside the domain (`E_DOMAIN`). Each case is a record that does not repeat the discriminator.

`field` and `get` can read only the discriminator of a union (`TYPE_UNION_FIELD` otherwise). Read the
rest with `match_tag`. Inside a case, `item` is the value seen as that case's record, discriminator
included; inside `default`, `item` is the union value:

```yaml
op: match_tag
value: {op: field, path: payment}
cases:
  card: {op: get, value: {op: item}, path: last4}
default: {op: lit, value: none}
```

The cases must cover every tag or have a `default` (`TYPE_NON_EXHAUSTIVE`), and their results must share
a common type. A missing or null value is passed on.

`tagged` builds a union value. The discriminator is set from `tag` and must not appear in `fields`:

```yaml
op: tagged
discriminator: kind
tag: card
fields: {last4: {op: field, path: card_last4}}
```

A record is never accepted where a union is expected; build it with `tagged`.

List items may also be nullable, as the type `{kind: nullable, of: ...}`. Such a list does not fit a
target whose items are not nullable: handle the nulls with `vmap` and `coalesce`.

Importers produce nullable items from JSON Schema and OpenAPI `items` that accept `null`, GraphQL lists
such as `[Int]`, and OData v4 collections with `Nullable="true"`. The list, or its items, stay `opaque`
when the item type is not modelled, when it is not known whether an item accepts `null`, or when an OData
collection does not state `Nullable`. PostgreSQL arrays are always `opaque`. A GraphQL or OData list with
nullable items of a recursive type is `opaque` too.

Reading, matching and building unions is provable.

<!-- feature: join-lookup -->

### Join and lookup

Both match records in a list by a key. The keys must be scalars of the same kind, and two identifiers of
different namespaces never match. A missing or null key is `E_MISSING` or `E_NULL`, never a silent
non-match.

`join` pairs items of two lists and returns records `{left, right}`:

```yaml
op: join
left: {op: field, path: lines}
right: {op: field, path: products}
on: {left: sku, right: id}
max_matches: 1
keep_unmatched: true
loss: products without an order line are dropped
```

Order follows the left list, then the right. `max_matches` is 1 to 1024; more matches for one left item
is `E_JOIN_BOUND`. Unmatched right items are always dropped. Unmatched left items are dropped unless
`keep_unmatched` is true, which keeps them as `{left}` alone. `loss` is required. `join` is outside the
proof fragment, so its obligations are UNKNOWN.

`lookup` returns the single item whose key equals `find`, or missing when there is none:

```yaml
op: lookup
value: {op: field, path: products}
key: id
find: {op: field, path: main_sku}
```

Two matching items are `E_JOIN_BOUND`. `lookup` is provable for lists up to the profile bound.

<!-- feature: time-zones -->

### Time zones and timestamp profiles

`ts_date` takes an optional `tz`, either `UTC` (the default) or a fixed offset `+hh:mm` or `-hh:mm`:

```yaml
{op: ts_date, value: {op: field, path: at}, tz: '+03:00'}
```

Named zones such as `Europe/Oslo` are refused (`DSL_TIME_ZONE`), because there is no pinned time zone
database. The operation stays outside the proof fragment.

A timestamp type may limit its fraction digits (`precision`, 0 to 9) and require UTC (`offset: utc`,
which accepts `Z` and `+00:00`). A value outside that profile is outside the domain, and a wider profile
cannot be assigned to a narrower one.

Importers set `precision` from PostgreSQL `timestamptz(p)` and `timestamp(p) with time zone` (0 to 6) and
from the `Precision` of an OData `Edm.DateTimeOffset` (0 to 9). A larger value is kept as an unmodelled
constraint. Without a declared precision, any number of digits is accepted.

<!-- feature: regex-subset -->

### Patterns and character sets

Patterns on strings and identifiers use a subset of ECMA-262 syntax, the dialect of JSON Schema, and
always match the whole string.

- **Supported:** literals and escapes, `.`, `\d \D \w \W \s \S`, classes with ranges, `^ $ \b \B`,
  groups, alternation, and the quantifiers `* + ? {n} {n,} {n,m}` with bounds up to 1000. `\d`, `\w`
  and `\b` are ASCII.
- **Not supported:** backreferences, lookahead and lookbehind, Unicode property escapes (`\p{...}`),
  flags, and empty classes. An importer keeps such a pattern as an unmodelled constraint and never
  approximates it.

`charset` on a string type is one character class, for example `[A-Z0-9]`, that every character must
belong to. A JSON Schema or OpenAPI `pattern` that is one anchored class with an optional quantifier, such
as `^[A-Z]{3}$`, is imported as a charset with length bounds, so proofs can use the length.

The runtime enforces both. A target field with a pattern or charset keeps `target_validity` UNKNOWN.
