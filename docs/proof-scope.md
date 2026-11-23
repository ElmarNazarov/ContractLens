# What a ContractLens proof covers

A result is only as strong as its scope. This page states the scope exactly; the same facts are
recorded inside every verification report (`profile`, `assumptions`, `narrowed`,
`overApproximated`, solver name and version, IR digests).

## Statuses

| Status | Meaning |
|---|---|
| PROVED | Z3 returned `unsat` for the negated property over the whole legal domain under the profile below. |
| COUNTEREXAMPLE | Z3 returned a model, it was decoded into concrete inputs, and the reference interpreter reproduced the violation. Undecodable or unconfirmed models are never shown as counterexamples; they become UNKNOWN. |
| UNKNOWN | Timeout, solver `unknown`, an operation or type outside the certified fragment, or a spurious model. |
| NOT_APPLICABLE | The obligation does not apply (for example, the domain is empty). |
| INVALID_DOMAIN | The declared legal domain is empty, so nothing is accepted vacuously. |

Empirical results (`TESTED_PASS`, `TESTED_FAIL`) come from seeded random inputs run through the
interpreter. They are reported next to the proof status and never upgrade it.

Verdict: `verified` only when every applicable obligation is PROVED; `rejected` when there is a
validated counterexample, an empty domain or a failing test; otherwise `inconclusive`.

## Obligations

- `domain_sat`: the legal domain (schema type narrowed by approved domain rules) is not empty.
- `totality`: no legal input makes the mapping raise a typed error (overflow, inexact rescale,
  missing index, unmatched enum).
- `target_validity`: every output satisfies the target schema constraints that are encoded.
- `collision:<path>`: two legal inputs that differ in a preserved path (modulo an approved
  equivalence) never produce the same output.
- `roundtrip_left`, `roundtrip_right`: inverse laws for `bijective` mode.
- `lens_get_put`, `lens_put_get`: lens laws for `lens` mode with an approved complement.

## Encoding

- Values are slots `{pres, null, v}`: a missing field and an explicit `null` are different.
- Integers and decimal units are unbounded SMT integers; every runtime overflow check of the
  interpreter (signed 64-bit, i128 for ratio intermediates) is encoded as an error condition.
- Decimals are exact scaled integers. Rounding modes are encoded exactly.
- Strings and enum values are `(id, length)` pairs; only equality and length are observable, which is
  sound for the operations in the fragment. String length is not capped.
- Timestamps are represented in canonical UTC form; this is listed under `narrowed`.

## Proof profile (defaults)

| Limit | Default |
|---|---|
| Per-obligation solver timeout | 60 s |
| Solver memory | 1 GiB |
| Obligations per job | 100 |
| Total budget per job | 30 min |
| List items unrolled | 8 (longer lists are outside the proof and listed under `narrowed`) |

Larger limits are a project setting (`profile`) and appear in the report.

## Outside the certified fragment (always UNKNOWN)

`concat`, `parse_int`, `to_string`, `ts_date`, multiplication of two variables, regex `pattern`
constraints on target strings, opaque or unsupported schema constructs (including those returned by
plugins), and lists whose minimum length exceeds the profile bound.

## Assumptions you approve

Domain rules (`domain:` in a mapping) and equivalences (`preserve: [{path, equiv}]`) narrow what is
proved. They are listed under `assumptions`, need the reviewer named in `lossPolicy`, and are part of
the IR digest, so changing them makes earlier results stale.

## Staleness

A result is tied to the source and target schema digests, the mapping spec digest and the IR digest.
`contractlens drift` and the server drift check mark results stale or broken when a schema revision
changes anything the mapping reads or writes.
