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
`split`) and the bounded vector operations with declared loss (`filter`, `fold` and its
accumulator `acc`) stay outside the certified fragment (UNKNOWN). Owner approval of this
reading of CL-NFR-03 is requested.
