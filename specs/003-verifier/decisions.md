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

## D-003-02: Meaning of a declared invariant (CL-FR-10, CL-FR-21)

Spec §8.1 asks that f respects an approved invariant R(x, f(x)). `invariants: [{name, expr}]` and
`preserve: [{path, to, relation}]` both compile to one boolean expression over `{src, out}`, judged by
the same interpreter and encoder as the mapping.

- Only an evaluation to `true` holds. Missing, null and evaluation errors are violations, so a
  partially defined invariant cannot pass vacuously.
- Inputs on which the mapping fails are excluded, as for `collision`; `totality` reports them.
- In a composition, the declarations of hop `k` relate the input and output of that hop over the
  inputs the whole chain maps. A hop's invariant may thus be PROVED in a chain and refuted alone.
- Invariants are not inferred, and a preserved path without `to` is not an error: existing mappings
  keep their verdicts and their spec and IR digests.

## D-003-03: Changes of an invariant are always reviewed (CL-FR-27)

Removing an invariant or relation, or changing its expression, target path or kind, is listed as a
contract weakening. Implication between two arbitrary expressions is not decided, so a stricter
replacement is listed too. Adding one, renaming one, or spelling out the default `exact` is not.

## D-003-04: Answers of a failing solver process (CL-NFR-06, CL-NFR-13)

An answer counts only if the process was not terminated by a signal, printed `sat` or `unsat` first,
and, for `sat`, gave exactly one value for each requested variable, by name. A value of the wrong sort
or outside the 128-bit range is not replaced by a default: the obligation is UNKNOWN. When a model is
minimized, the first model is kept and used if the minimized one does not decode or is not confirmed.

## D-003-05: Opaque parts of a target (CL-FR-20, CL-FR-21)

The runtime guard skips opaque fields. The encoding skips them as well and records them, so `totality`,
`collision` and invariants remain decidable for such targets; `target_validity` stays UNKNOWN.
