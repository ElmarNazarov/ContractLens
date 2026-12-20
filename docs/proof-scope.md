# What a ContractLens proof covers

A result is only as strong as its scope. This page states the scope exactly; the same facts are
recorded inside every verification report (`profile`, `assumptions`, `narrowed`,
`overApproximated`, solver name and version, IR digests).

## Statuses

| Status | Meaning |
|---|---|
| PROVED | Z3 returned `unsat` for the negated property over the whole legal domain under the profile below. |
| COUNTEREXAMPLE | Z3 returned a model, it was decoded into concrete inputs, and the reference interpreter reproduced the violation. Undecodable or unconfirmed models are never shown as counterexamples; they become UNKNOWN. |
| UNKNOWN | Timeout, solver `unknown`, an operation or type outside the certified fragment, or a spurious model. Also a law the mode declares but that cannot be checked: `bijective`/`lens` without an inverse, the inverse laws of a composition, or a preserved path (or an inverse law over a schema) with an opaque part the proof does not model. These are never PROVED vacuously and never NOT_APPLICABLE. |
| NOT_APPLICABLE | The obligation does not apply (the legal domain is empty). |
| INVALID_DOMAIN | The declared legal domain is empty, so nothing is accepted vacuously. |

Empirical results (`TESTED_PASS`, `TESTED_FAIL`) come from seeded random inputs run through the
interpreter. They are reported next to the proof status and never upgrade it.

Verdict: `verified` only when every applicable obligation is PROVED over the whole legal domain;
`rejected` when there is a validated counterexample, an empty domain or a failing test; otherwise
`inconclusive`. A proof that relies on a narrowing by the proof profile (see `narrowed` below) holds
only for that subset of the contract, and the runtime does not enforce the subset. Such a report
lists the narrowings under `narrowedScope` and its verdict is `inconclusive`, never `verified`, so
`requireVerified` and strict gates do not pass on it. Declare the bound in the schema (for example
`maxItems`) or raise the profile bound to remove the narrowing.

## Obligations

- `domain_sat`: the legal domain (schema type narrowed by approved domain rules) is not empty.
- `totality`: no legal input makes the mapping raise a typed error (overflow, inexact rescale,
  missing index, unmatched enum).
- `target_validity`: every output satisfies the target schema constraints that are encoded.
- `collision:<path>`: two legal inputs that differ in a preserved path (modulo an approved
  equivalence) never produce the same output.
- `collision@stage<k>:<path>`: in a composition, the same for a path that hop `k` (counted from
  0) declares preserved, over that hop's input, checked end to end. A counterexample names the
  first hop after which the two inputs can no longer be told apart (the loss path).
- `roundtrip_left`, `roundtrip_right`: inverse laws for `bijective` mode. `roundtrip_right`
  (`f(g(y)) = y`) speaks only about the target values the inverse accepts.
- `lens_get_put`, `lens_put_get`: lens laws for `lens` mode with an approved complement.
- `inverse_totality`: the inverse (`bijective`) is defined and lands in the legal source domain for
  every legal target value, so the mapping is onto the target domain; for `lens`, put is defined
  and legal for every legal view and retained complement. The operational guards of a lens put
  (snapshot version, TTL, tamper check, and an entity key rebuilt from the view that must match the
  snapshot's key) are not part of the obligation: a put across entities or of a stale snapshot is
  refused at runtime with `E_COMPLEMENT_*` even where this obligation is PROVED.
- A composition of `bijective` (or `bijective`/`lens`) hops lists the inverse laws as UNKNOWN: they
  are not encoded end to end, so such a chain is never `verified`. A mixed chain lists the laws of
  every invertible hop as `<law>@stage<k>` (UNKNOWN). Verify each hop on its own.
- Schema constraints an importer could not model are listed as assumptions tagged with their side.
  An unmodeled **target** constraint keeps `target_validity` UNKNOWN; an unmodeled **source**
  constraint keeps `inverse_totality` and `lens_put_get` UNKNOWN (they produce source values). For
  forward obligations an unmodeled source constraint only over-approximates the domain, which is
  sound. Retained relationship structure (OData navigation properties) is not a value constraint.

## Encoding

- Values are slots `{pres, null, v}`: a missing field and an explicit `null` are different.
- Integers and decimal units are unbounded SMT integers; every runtime overflow check of the
  interpreter (signed 64-bit, i128 for ratio intermediates) is encoded as an error condition.
- Decimals are exact scaled integers. Rounding modes are encoded exactly.
- Strings and enum values are `(id, length)` pairs; only equality and length are observable, which is
  sound for the operations in the fragment. String length is not capped, so a proof also covers the
  64-character profile of CL-NFR-03 (`specs/003-verifier/decisions.md`, D-003-01).
- Integers without declared bounds and decimals with precision above 18 are limited to the signed
  64-bit runtime representation; the IR lists each such narrowing as an assumption (`source
  integers without declared bounds (...)`, `... is limited to 18 significant digits`), and the
  adapter guard rejects values outside it.
- Open records: proofs model declared fields only. `bijective` and `lens` refuse open source or
  target records unless the schema or an approved `closed: true` domain rule closes them (the
  runtime guard then rejects undeclared keys); `explicit_loss` lists the dropped undeclared
  properties as an assumption.
- Timestamps are opaque strings of any length a legal RFC 3339 form can have (20 to 35
  characters, fewer with a declared `precision`); only equality and length are observable. This is
  listed under `overApproximated`. A value whose profile (fraction digits, offset policy) is wider
  than the target's does not type-check.
- A tagged union is its tag plus the fields of every case; only the fields of the case the tag
  names are constrained, compared and validated. The set of tags is closed and the runtime guard
  enforces it.
- `match_tag` is encoded case by case. `lookup` is encoded over the unrolled items: an absent key
  and a second matching item are error conditions of `totality`.
- A vector item may be `null` only if its type says so (`nullable` items).
- Source `pattern`, `format` and `charset` constraints are ignored by the encoding, which widens
  the domain (`overApproximated`); the runtime guard enforces them.
- A chain hand-off into a closed record rejects undeclared keys, exactly like the runtime guard.
  A hand-off into a timestamp or date field from a value not known to be one (another type, or a
  key an open intermediate record carries without declaring it) is outside the fragment (UNKNOWN).

## Proof profile (defaults)

| Limit | Default |
|---|---|
| Per-obligation solver timeout | 60 s |
| Solver memory | 1 GiB |
| Obligations per job | 100 |
| Total budget per job | 30 min |
| List items unrolled | 8 (longer lists are outside the proof, listed under `narrowed`, and keep the verdict from `verified`) |

Larger limits are a project setting (`profile`) and appear in the report.

## Outside the certified fragment (always UNKNOWN)

`concat`, `parse_int`, `to_string`, `ts_date` (in any time zone), `split`, `filter`, `join`, `fold`
and its accumulator `acc`, multiplication of two variables, regex `pattern` and `charset`
constraints on target strings, opaque or unsupported schema constructs (including those returned
by plugins, and unions without an unambiguous discriminator), and lists whose minimum length
exceeds the profile bound.

## Assumptions you approve

Domain rules (`domain:`/`targetDomain:` in a mapping, including `closed: true` and the spec 7.1
`decimalScale`/`minMinor`/`maxMinor` form), equivalences and tolerances (`preserve: [{path, equiv |
tolerance, rationale}]`), allowed losses (`lossPolicy.allow`, with an optional `severity`) and a
retained lens complement (its fields, key, TTL and any PII it keeps) weaken what is claimed. Each one
is written to `assumptions` with the reviewer and rationale named in `lossPolicy` (or "no reviewer
named"), and they are part of the IR digest, so changing them makes earlier results stale. The
reviewer in the mapping text is self-declared: the compiler warns (`POLICY_REVIEWER_MISSING`) when a
weakening has none, and the binding approval is the server's approval of the revision by a reviewer
who is not its author. Raised typed-node limits (`approved limits override: ...`) are listed the same
way.

The `lossPolicy.reviewer` field is a label written in the mapping text itself. It authorizes
nothing: the author of a revision could name anyone. On the server, a revision that weakens the
contract compared with the mapping's latest approved version (a new or wider equivalence or
tolerance, a new or narrower domain rule, an allowed loss, a removed prohibition or preserved
path, a changed mode, a complement that keeps more) is approved only by a domain reviewer of the
project who is not its author, even when the project allows self-approval. Domain reviewers are the
Owner-managed `domainReviewers` list of the project policy, or every Owner, Admin and Reviewer when
the list is empty. A domain reviewer can also accept the weakening through a `loss-acceptance`
approval request bound to the revision's digest. The weakenings are stored on the mapping version
and listed in the `mapping.approve` audit record. The CLI has no reviewer identities: there,
approving a revision is the act of committing it.

## Staleness

A result is tied to the source and target schema digests, the mapping spec digest and the IR digest.
`contractlens drift` and the server drift check mark results stale or broken when a schema revision
changes anything the mapping reads or writes.
