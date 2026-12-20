# Decisions: Canonical types, mapping DSL, type checker, IR and interpreter

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## D-001-01: Spec 7.1 minor-unit domain keys (CL-FR-07, CL-FR-14)

The spec 7.1 example writes a decimal domain as `{decimalScale, minMinor, maxMinor}`. These keys
are accepted literally, next to `min`/`max`/`maxFractionDigits`:

- `decimalScale: s` is the number of fraction digits, i.e. `maxFractionDigits: s`. Giving both
  with different values is `DOMAIN_INVALID`; a scale above 18 is `DOMAIN_INVALID`.
- `minMinor`/`maxMinor: m` is the exact decimal `m * 10^-decimalScale` (no rounding). They need
  `decimalScale`. The bound is intersected with `min`/`max` and with the schema bounds. A bound
  that is not representable at the field's scale is `DOMAIN_INVALID`, like `min`/`max`.
- Example: `maxMinor: 100000000` at `decimalScale: 2` is `max 1000000.00`.

The keys apply to decimal fields only. The rule is kept as written in the IR assumptions
(`domain amount: {...}`), so the digest changes when the rule changes.

## D-001-02: Open records and the `$` root key (CL-FR-07, spec 8.2)

An open record accepts undeclared properties and drops them; proofs model declared fields only.

- `bijective` and `lens`: any reachable open record in the source or target is
  `POLICY_OPEN_RECORD` (error). The remedy is a closed schema (`additionalProperties: false`) or
  an approved domain rule `closed: true`, which the runtime guard enforces (undeclared keys are
  `E_DOMAIN`). Records inside vector items have no domain path and must be closed in the schema.
- `explicit_loss`: open source records not covered by `lossPolicy.allow` are reported as a
  `POLICY_OPEN_RECORD` warning and an IR assumption ("undeclared properties of open source records
  (...) are dropped: only declared fields are preserved"). This keeps existing explicit-loss
  mappings over open schemas valid while making the loss visible; owner question: should this be
  an error as well?
- `preserve_selected`: unchanged (only the declared preserved projection is claimed).
- Records are never closed silently. The domain-rule key `$` addresses the root record
  (`domain: {$: {closed: true}}`, `targetDomain: {$: {closed: true}}`); on `$` only `closed` is
  meaningful, anything else is `DOMAIN_INVALID`.

## D-001-03: Inverses and complements only where the mode verifies them (CL-FR-16, CL-FR-17)

A user-written `inverse` is accepted only in `bijective`/`lens` (`DSL_INVERSE_MODE` otherwise), a
`complement` only in `lens` (`DSL_COMPLEMENT_MODE`). Other modes have no round-trip obligations,
so an inverse there would be shipped unverified. Defence in depth in the interpreter:
`backward_value` returns `E_NO_INVERSE` and `lens_get`/`lens_put` return `E_NO_COMPLEMENT` for an
IR of any other mode, whatever it carries.

A lens complement must declare `key` (`DSL_COMPLEMENT_KEY_REQUIRED`); a missing `ttlSeconds` is a
`COMPLEMENT_NO_TTL` warning (retention risk) and an optional or nullable key is a
`COMPLEMENT_KEY_OPTIONAL` warning. The IR records "complement retains [...] keyed by ..., TTL ...;
an expired or deleted snapshot makes put unavailable". PII anywhere inside a retained value
(nested record fields, vector items) needs `allowSensitive`; the classified paths are recorded in
`ComplementIr.sensitive` and in the assumptions.

## D-001-04: Synthesized inverses of widening copies (CL-FR-16)

A copy into a wider target type is inverted by the matching exact conversion back:
integer into decimal by `exact_minor_units` at scale 0, decimal into a larger scale by `rescale`
with `exact` rounding, enum/identifier/date/timestamp into string (or a larger enum) by
`cast_exact` to the source type. These fail at runtime (`E_INEXACT`, `E_CAST`) on target values
outside the source domain, and the verifier's `inverse_totality` decides whether the mapping is
onto. When no exact back-conversion exists, or the synthesized inverse does not type-check, the
result is an `INVERSE_UNAVAILABLE` warning (round-trip obligations not applicable), never an
error at an `/inverse` location the author did not write. Errors in a user-provided inverse are
never downgraded. No inverse is synthesized for a mapping that already failed to type-check.

## D-001-05: Loss-contract provenance (CL-FR-18)

`lossPolicy` gains `severity` (per allowed or prohibited path: `low`, `medium`, `high`,
`critical`) and `rationale`; a preserved item gains `rationale`. Approved equivalences,
tolerances and allowed losses are written to the IR assumptions with severity, reviewer and
rationale, so they reach every report and the IR digest. The reviewer named in the text is
self-declared; the binding control is the server's approval of the revision by a reviewer who is
not its author. A weakening construct (domain rule, equivalence, tolerance, allowed loss,
retained complement) without a reviewer is therefore a `POLICY_REVIEWER_MISSING` **warning**, not
an error: making it an error would change the verdicts of existing examples and bench cases,
which needs an owner decision (spec item: `POLICY_REVIEWER_REQUIRED` is optional).

## D-001-06: Annotation sets (CL-FR-08)

An annotation set names the schema it was reviewed for (`schema`, the logical project schema
name) and its digest. A set that names a schema whose digest changed is `ANNOTATIONS_STALE`
(error) instead of silently disappearing. `approved: true` requires a non-empty `reviewer`
(`ANNOTATIONS_REVIEWER_REQUIRED`). Equality relations other than `exact` are
`ANNOTATION_EQUALITY_UNSUPPORTED` until a reviewed quotient exists; a schema field that declares
one is a `SCHEMA_EQUALITY_IGNORED` warning (proofs compare exactly, which is never weaker). A set
is applied entirely or not at all. The compiler refuses mappings over a schema whose annotations
failed (`SCHEMA_ANNOTATIONS_INVALID`), so stale or unreviewed semantics never reach a proof.

## D-001-07: Typed-node budget (CL-NFR-02)

The mapping AST (`maxExprNodes`) and each resolved source/target type (`maxTypeNodes`) are
limited to 1000 nodes by default. Raw documents keep their larger `maxNodes` budgets (they carry
descriptions and examples that never become types). `Limits::for_mappings_approved` raises the
typed budgets (never lowers them); the compiler records a raised budget in the IR assumptions
("approved limits override: ..."). Wiring a project/profile setting to it is a CLI/server task.

## D-001-08: 64-bit runtime domain (CL-NFR-03)

The runtime represents integers and decimal units as signed 64-bit values. Integer fields without
declared bounds and decimals with precision above 18 are therefore narrowed; the compiler states
this as an IR assumption per side, so a report never claims the wider schema domain. Values
outside it are `E_DOMAIN` at the adapter guard.

## D-001-09: `SEMANTICS_VERSION` `cl-sem-2`

Bumped because evaluation and IR shape changed: vectors are brought to their unified item type
(recursively) and uniqueness uses numeric equality; inverses run only in bijective/lens mode and
lens operations only in lens mode; a literal that is not an exact value of its type is an error
(`E_INTERNAL`) instead of an approximation; domain rules can close records; complements record
PII paths. Results bound to `cl-sem-1` become stale.

## D-001-10: IR validation and runtime error codes (CL-FR-13)

`TransformIr::validate()` checks IR version, operator arity, result and literal types, decimal
scales, positive ratio denominators, `item`/`acc` scopes, unique outputs, depth (256) and size
(10^6 nodes). `TransformIr::from_json_validated` is the load path for IRs from outside the
compiler. The interpreter itself no longer indexes operands unchecked and refuses a non-positive
ratio denominator, so a malformed IR is `E_INTERNAL`, never a panic. All runtime error codes are
listed in `contractlens_core::ERROR_CODES` (with `describe_error_code`); a test checks that every
code the crate emits is listed.

## D-001-11: Tagged unions, nullable items, string and timestamp constraints (CL-FR-07)

- `TaggedUnion(discriminator, cases)` is an object whose discriminator property is a string naming
  one case; the other properties are those of that case's record, which does not repeat the
  discriminator. The set of cases is closed: a missing, non-string or undeclared tag is outside
  the domain (`E_DOMAIN`, `E_TARGET_INVALID`).
- Only the discriminator of a union can be read by a path (`payment.kind`); case fields are read
  inside `match_tag`, where `item` is the record of the case. `match_tag` is exhaustive
  (`TYPE_NON_EXHAUSTIVE`) unless it has a `default`. `tagged` constructs a value. There is no
  implicit conversion between records and unions or between different discriminators, and a union
  is assignable only when the target has every case. A preserved path, domain rule, equivalence
  or tolerance addresses the union as a whole, never a field of one case.
- The policies look inside the cases: PII in a retained complement, open case records in
  reversible modes, unsupported parts, narrowed numbers, units.
- No inverse is synthesized for a `match_tag`; a written one is verified. A plain copy of a union
  is inverted by the copy back.
- `Nullable<T>` is the type of vector items that may be `null`. Record fields keep their
  `nullable` flag. A vector with nullable items is not assignable to one without: the mapping
  handles the nulls (`vmap` with `coalesce`). Importers do not produce the type: arrays with
  nullable items stay unsupported there, as before.
- `String.charset` is one character class every character must belong to. `Timestamp` has a
  profile, `precision` (0 to 9 fraction digits) and `offset` (`required` or `utc`); a wider
  profile is not assignable to a narrower one.
- A type that breaks these rules, or has a pattern outside the certified subset, is
  `SCHEMA_TYPE_INVALID` at compile time.

## D-001-12: Certified regex subset (CL-FR-07, spec 8.2)

Patterns in the IR use ECMA-262 syntax with the `u` flag (the dialect of JSON Schema) and match
the whole string. The subset is literals, escapes, ASCII `\d \w \b`, `\s`, `.`, bracket classes,
anchors, groups, alternation and bounded quantifiers; it is translated construct by construct to
a linear-time engine. Lookaround, backreferences, Unicode properties, flags and anything else are
refused with a reason (`crates/core/src/regex_subset.rs`). Before, a pattern was read as Rust
`regex` syntax, where `\d` and `\w` are Unicode classes, so the runtime could accept strings the
source schema refuses.

## D-001-13: `join` and `lookup` (CL-FR-15, spec 2 "keys/join with declared bounds")

- `join` pairs every left item with the right items that have an equal key, in order, as records
  `{left, right}`. `max_matches` (1 to 1024) bounds the matches per left item; one more is
  `E_JOIN_BOUND`. Unmatched items are dropped unless `keep_unmatched`; the mandatory `loss` text
  is an IR assumption.
- `lookup` is the item with the given key, or missing. Two items with that key are
  `E_JOIN_BOUND`.
- An absent key on either side is `E_MISSING` or `E_NULL`, never a silent non-match. Keys are
  scalars of the same kind, and identifiers of different namespaces are not comparable.
- One evaluation makes at most 10,000,000 key comparisons and 100,000 result items (`E_LIMIT`).
- A revision that adds a join, changes its loss text, stops keeping unmatched items or lowers the
  match bound is a contract weakening (`join_loss_declared`): no proof covers a join, so its
  declaration is all a reviewer has. Raising the bound is not.

## D-001-14: Fixed-offset time zones (CL-FR-14)

`ts_date` takes `tz`: `UTC` (the default, omitted in the IR) or a fixed offset `+hh:mm`/`-hh:mm`.
The instant is converted, not the wall-clock text. Named zones are `DSL_TIME_ZONE`: their rules
change with the time zone database, which would make evaluation depend on the host.

## D-001-15: `SEMANTICS_VERSION` `cl-sem-3`

Bumped because the meaning of patterns changed (D-001-12): an IR with the pattern `\d+` accepted
non-ASCII digits before and refuses them now, so results computed under `cl-sem-2` describe a
different domain. The IR of a mapping that uses none of the new types and operations is unchanged
except for this version string; the golden digests were regenerated for that reason only.

## D-001-16: UnitValue as an annotated number (CL-FR-07, CL-FR-08, CL-FR-14)

Proposed in [ADR-0005](../../docs/adr/0005-unit-value.md), awaiting maintainer acceptance: a value with
a unit stays an `Int` or `Decimal`, and its unit, dimension and currency field are annotations checked
by the type checker. The grammar, operations and limits are documented for users in
[`docs/dsl-reference.md`](../../docs/dsl-reference.md).
