# Analyze: Canonical types, mapping DSL, type checker, IR and interpreter

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-07, CL-FR-08, CL-FR-11, CL-FR-12, CL-FR-13, CL-FR-14, CL-FR-15, CL-FR-16, CL-FR-17, CL-NFR-07, CL-T-07, CL-T-10, CL-T-11, CL-T-12, CL-T-13, CL-T-17

## Conflicts between the Master spec and the implementation

- Resolved 2026-12-20: CL-NFR-02 and §11 require nesting to be rejected by the depth limit, but a mapping or project file with deep block nesting (`- - - … x`, about 2 KB for 1000 levels) overflowed the stack in yaml_rust2's recursive `Parser::load`, used by `srcmap::parse`, and aborted the process. `srcmap::parse` now pulls events iteratively; `crates/core/tests/fuzz_parsers.rs::deep_nesting_is_rejected_without_crashing` guards it. The same fuzz run found a panic on a key with an unclosed `[` (`keys_with_unclosed_brackets_give_diagnostics`), also fixed.
- Spec §2 (DSL row) lists keys/join with declared bounds; the DSL offers vmap, split, filter and fold only (CL-FR-15 gap).
- Spec §7.1 lists UnitValue and TaggedUnion as canonical types; UnitValue is a Decimal with a unit annotation and TaggedUnion is imported as opaque (CL-FR-07 gap).

## Open assumptions

- The interpreter is the reference semantics for the encoder, the WASM runtime and the wrappers.
- CL-NFR-07 (p95 ≤ 1 s on the 8 vCPU / 32 GiB reference) needs the reference machine; no measurement exists.

## Unresolved items carried by the RTM

- CL-FR-07 (implemented): UnitValue is modelled as a Decimal plus a unit/dimension annotation, not a distinct type; TaggedUnion is imported as opaque (proofs over it are UNKNOWN).
- CL-FR-08 (implemented): Annotation sets are applied only when their schema digest matches; there is no dedicated automated test for annotation versioning.
- CL-FR-15 (implemented): keys/join with declared bounds (spec §2 support matrix, DSL row) is not implemented; the DSL offers vmap, split, filter and fold only.
- CL-NFR-07 (implemented): p95 on the 8 vCPU / 32 GiB reference machine was not measured.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
