# 001-core-semantics: Canonical types, mapping DSL, type checker, IR and interpreter

## Scope

Missing is distinct from null; decimals are exact scaled integers; the DSL is declarative and bounded; the interpreter is the reference semantics for proofs, WASM and wrappers.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-07 | Canonical type system — missing vs null, exact decimals, enum, unit dimensions, IDs, records/bounded arrays and constraints | implemented |
| CL-FR-08 | Semantic annotation — field domain/unit/identity/authority/provenance and approved equality relation | implemented |
| CL-FR-11 | DSL parser — grammar, AST, diagnostic path/span, complexity limits, no arbitrary eval | verified |
| CL-FR-12 | Type checker — source/target compatibility, totality/exhaustiveness, explicit narrowing/conversion, no implicit unsafe casts | verified |
| CL-FR-13 | Canonical IR and interpreter — deterministic pure evaluation, canonical error codes/effect-free semantics and source span | verified |
| CL-FR-14 | Numeric/unit semantics — exact scaled integers, explicit bounds/rounding mode, overflow checked, units/rates declared | verified |
| CL-FR-15 | Record/enum/list semantics — field coverage, missing/null/default, explicit cardinality and list/aggregation order | implemented |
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

- CL-FR-07: UnitValue is modelled as a Decimal plus a unit/dimension annotation, not a distinct type. Nullable items, charsets and timestamp profiles have no importer.
- CL-FR-08: Annotation sets are applied only when their schema digest matches; there is no dedicated automated test for annotation versioning.
- CL-FR-15: keys/join with declared bounds (spec §2 support matrix, DSL row) is not implemented; the DSL offers vmap, split, filter and fold only.
- CL-NFR-07: p95 on the 8 vCPU / 32 GiB reference machine was not measured.

Non-goals and decisions are recorded in `decisions.md`.
