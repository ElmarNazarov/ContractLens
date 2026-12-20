# 001-core-semantics: Canonical types, mapping DSL, type checker, IR and interpreter

## Scope

Missing is distinct from null; decimals are exact scaled integers; the DSL is declarative and bounded; the interpreter is the reference semantics for proofs, WASM and wrappers.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-07 | Canonical type system — missing vs null, exact decimals, enum, unit dimensions, IDs, records/bounded arrays and constraints | implemented |
| CL-FR-08 | Semantic annotation — field domain/unit/identity/authority/provenance and approved equality relation | verified |
| CL-FR-11 | DSL parser — grammar, AST, diagnostic path/span, complexity limits, no arbitrary eval | verified |
| CL-FR-12 | Type checker — source/target compatibility, totality/exhaustiveness, explicit narrowing/conversion, no implicit unsafe casts | verified |
| CL-FR-13 | Canonical IR and interpreter — deterministic pure evaluation, canonical error codes/effect-free semantics and source span | verified |
| CL-FR-14 | Numeric/unit semantics — exact scaled integers, explicit bounds/rounding mode, overflow checked, units/rates declared | verified |
| CL-FR-15 | Record/enum/list semantics — field coverage, missing/null/default, explicit cardinality and list/aggregation order | verified |
| CL-FR-16 | Inverse synthesis — generate inverse only from supported reversible transforms/domain; else collision or unknown | verified |
| CL-FR-17 | Complement/lens mode — explicit approved residual fields/state version, put/get semantics, privacy retention; no hidden loss | verified |
| CL-NFR-07 | Small typed parse/check p95 ≤1s 1000-node fixture 8vCPU/32GiB reference, solver measured separately | implemented (unmeasured) |
| CL-T-07 | canonical types preserve identifiers/null vs absent, exact decimal, constraints (FR07) | verified |
| CL-T-10 | malformed/huge DSL, arbitrary shell/network rejected with span (FR11) | verified |
| CL-T-11 | non-exhaustive enum, required missing output, implicit unsafe narrowing fail or explicit unknown (FR12) | verified |
| CL-T-12 | same spec→same IR and reference interpreter values/errors (FR13) | verified |
| CL-T-13 | exact minor units and rounding edge, overflow bounds, currency annotation (FR14) | verified |
| CL-T-17 | complement mode GetPut/PutGet verified within domain, missing/stale/complement deny (FR17) | verified |

## Known gaps

- CL-FR-07: UnitValue is a number with a checked unit, dimension and currency annotation, not a distinct type (ADR-0005, proposed). Nullable items, charsets and timestamp profiles exist in the type system but no importer produces them.
- CL-NFR-07: p95 13.7 ms (preserve_selected) and 24.6 ms (bijective) for a 1000-node mapping. Measured on a machine that is not the reference one (7 vCPU, 5 GiB container), so the result is not certified; see bench/perf/results.

Non-goals and decisions are recorded in `decisions.md`.
