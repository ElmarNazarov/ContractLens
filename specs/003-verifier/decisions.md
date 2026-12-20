# Decisions: Obligations, SMT encoding, witnesses and repairs

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## D-003-01: Unbounded string abstraction covers the 64-character proof profile (CL-NFR-03)

CL-NFR-03 names a string length of 64 in the certified proof profile. The encoder models strings
and enum values as `(id, length)` pairs with an **unbounded** length (bounded only by the schema
`maxLength`). Only equality and length are observable for the operations in the fragment, so
every behaviour of a string of at most 64 characters is also a behaviour of the abstraction:
a property PROVED over the unbounded abstraction holds for the 64-character profile, and a
counterexample is still replayed by the interpreter before it is shown. No narrowing to 64
characters is added, because a narrowing would make a proof cover less than the runtime accepts
(and, per the proof scope, would keep the verdict from `verified`). Operations whose string
semantics are not captured by `(id, length)` (`concat`, `parse_int`, `to_string`, `ts_date`,
`split`) and the bounded vector operations with declared loss (`filter`, `join`, `fold` and its
accumulator `acc`) stay outside the certified fragment (UNKNOWN). Owner approval of this
reading of CL-NFR-03 is requested.

## D-003-02: Encoding of tagged unions, `lookup` and nullable items (CL-FR-19)

- A union value is its tag and one set of fields per case. The domain condition, equality, target
  validity and `match_tag` look only at the case the tag names. A hand-off or target without the
  active case is invalid, as at runtime.
- `match_tag` encodes every body under the condition of its tag; a body outside the fragment makes
  the whole obligation UNKNOWN, even if its case looks unreachable.
- `lookup` is a chain over the unrolled items; an absent key and a second match are error
  conditions. `join` is not encoded: its result has a data-dependent length.
- Charsets and patterns of a target are UNKNOWN. On a source they are ignored, which widens the
  domain, and they are listed under `overApproximated`. The same holds for the offset policy of a
  timestamp profile; its fraction digits bound the encoded length. A narrower target profile is
  refused by the type checker, and at a chain hand-off it is UNKNOWN, so it is never assumed.
- Decimals inside a vector, record or union that merges parts of different scales are rescaled at
  runtime with an overflow check. This check is now part of the encoding at every depth; before,
  it was encoded only for a decimal result, and `totality` of, for example, a vector of an
  unbounded integer and a decimal was PROVED although a large integer fails with `E_OVERFLOW`.
