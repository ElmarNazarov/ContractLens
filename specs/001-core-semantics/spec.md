# 001-core-semantics: Canonical types, mapping DSL, type checker, IR and interpreter

## Scope

Missing is distinct from null; decimals are exact scaled integers; the DSL is declarative and bounded; the interpreter is the reference semantics for proofs, WASM and wrappers.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-07 | Canonical type system — missing vs null, exact decimals, enum, unit dimensions, IDs, records/bounded arrays and constraints | partial |
| CL-FR-08 | Semantic annotation — field domain/unit/identity/authority/provenance and approved equality relation | partial |
| CL-FR-11 | DSL parser — grammar, AST, diagnostic path/span, complexity limits, no arbitrary eval | covered |
| CL-FR-12 | Type checker — source/target compatibility, totality/exhaustiveness, explicit narrowing/conversion, no implicit unsafe casts | covered |
| CL-FR-13 | Canonical IR and interpreter — deterministic pure evaluation, canonical error codes/effect-free semantics and source span | covered |
| CL-FR-14 | Numeric/unit semantics — exact scaled integers, explicit bounds/rounding mode, overflow checked, units/rates declared | covered |
| CL-FR-15 | Record/enum/list semantics — field coverage, missing/null/default, explicit cardinality and list/aggregation order | covered |
| CL-FR-16 | Inverse synthesis — generate inverse only from supported reversible transforms/domain; else collision or unknown | covered |
| CL-FR-17 | Complement/lens mode — explicit approved residual fields/state version, put/get semantics, privacy retention; no hidden loss | covered |
| CL-NFR-07 | Small typed parse/check p95 ≤1s 1000-node fixture 8vCPU/32GiB reference, solver measured separately | unmeasured |
| CL-T-07 | canonical types preserve identifiers/null vs absent, exact decimal, constraints (FR07) | covered |
| CL-T-10 | malformed/huge DSL, arbitrary shell/network rejected with span (FR11) | covered |
| CL-T-11 | non-exhaustive enum, required missing output, implicit unsafe narrowing fail or explicit unknown (FR12) | covered |
| CL-T-12 | same spec→same IR and reference interpreter values/errors (FR13) | covered |
| CL-T-13 | exact minor units and rounding edge, overflow bounds, currency annotation (FR14) | covered |
| CL-T-17 | complement mode GetPut/PutGet verified within domain, missing/stale/complement deny (FR17) | covered |

## Known gaps

- CL-FR-07: UnitValue is modelled as a Decimal plus a unit/dimension annotation, not a distinct type. Tagged unions are a type (`decisions.md` D-001-11); importers produce them only from unions with an unambiguous discriminator. Nullable items, charsets and timestamp profiles exist in the type system but no importer produces them.
- CL-FR-15: `join` and `ts_date` are runtime-only: obligations that depend on them are UNKNOWN.
- CL-FR-08: Annotation sets name their schema and digest; stale, unreviewed or unsupported sets block compilation (`decisions.md` D-001-06, tested in `crates/core/tests/policy.rs`). Server-side annotation revisions with reviewer approval are not implemented. Equality relations other than `exact` are refused, not modelled.
- CL-FR-07: `explicit_loss` over open source records warns and records the dropped properties as an assumption instead of failing (D-001-02, owner question).
- CL-FR-18 (owned by 003): a weakening without a reviewer is a warning, not an error (D-001-05).
- CL-NFR-07: p95 on the 8 vCPU / 32 GiB reference machine was not measured.

Non-goals and decisions are recorded in `decisions.md`.
