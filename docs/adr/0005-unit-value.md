# ADR-0005: UnitValue is an annotated number, not a separate type

Status: proposed. Acceptance is the maintainer's decision.

Requirements: CL-FR-07, CL-FR-08, CL-FR-14; spec §7.1.

## Context

Spec §7.1 lists `UnitValue(dimension, unit, exact numeric)` among the canonical types. The sources
ContractLens imports do not carry such a type. They carry plain numbers, and the unit is known from
documentation, from a schema extension (`x-unit`) or from a reviewed annotation set.

Two designs fit:

1. a `UnitValue` type in the schema IR, next to `Int` and `Decimal`;
2. a plain `Int` or `Decimal`, with the unit and dimension stored as annotations on the field and
   checked by the type checker.

## Decision

Use the second design. A value with a unit is an exact number (`Int` or `Decimal`). Its `unit`,
`dimension` and `currencyField` are annotations of the field that holds it. The type checker reads
them, infers a unit for every expression, and rejects a mapping that mixes or converts units
implicitly. At runtime the value is a plain number.

## What is enforced

All checks are static, in `crates/core/src/typecheck.rs`, so a mapping that fails one has no IR and
cannot be verified or compiled.

| Situation | Result |
|---|---|
| `add`, `sub`, a comparison, `coalesce`, the branches of `if`, or the init and body of `fold` combine two different units | error `TYPE_UNIT_MISMATCH` |
| The same with two different dimensions | error `TYPE_DIMENSION_MISMATCH` |
| A value in one unit or dimension is assigned to a target field annotated with another | the same two errors |
| An amount is written to a target field that has a `currencyField`, but that currency field is not copied from the source amount's own currency field | error `TYPE_CURRENCY_MISMATCH` |
| A record or list is copied as a whole | nested annotated fields are compared pairwise by name |
| A nested value is computed, so its annotations cannot be traced to a source field | warning `UNIT_UNCHECKED` |

How an operation changes the inferred unit:

| Operations | Unit | Dimension and currency |
|---|---|---|
| `neg`, `rescale`, `cast_exact`, `index`, `filter` | kept | kept |
| `scale_ratio`, `exact_minor_units`, `from_minor_units` | cleared: the author wrote an explicit conversion | kept |
| `mul` and every other operation | cleared | cleared |

## What is not enforced

- **A missing annotation is compatible with anything.** Units are checked only where both sides
  declare one. An unannotated schema gets no unit checks.
- **Conversion factors are not verified.** After `scale_ratio` the unit is unknown, so assigning
  the result to any unit of the same dimension passes. `numer: 1, denom: 100` from metres to
  kilometres type-checks. The dimension check still rejects metres to kilograms.
- **Products have no derived unit.** `price * quantity` loses both annotations.
- **The solver does not see units.** No proof obligation mentions them. `PROVED` says nothing about
  a wrong factor.
- **Unit and dimension names are compared as exact strings.** `kg` and `KG` differ, and no registry
  knows that `kg` is a mass.

## Consequences

- The interpreter, the SMT encoding and the WASM runtime have one kind of number, so there is less
  that can disagree between them.
- Importers do not have to guess a unit. A reviewed annotation set can add one later without
  changing the field's type.
- Adding an annotation changes the schema digest. Results that depended on the old digest become
  stale.
- The canonical type list differs from the wording of spec §7.1. Accepting this ADR means accepting
  that difference for CL-FR-07.

## What would change this decision

- A supported source format with a native quantity type, whose values carry their unit in the
  payload. The unit would then be data, and data has to be typed and proved.
- A need to prove conversions, for example that a factor matches a registry of units. That needs
  units in the IR and a trusted table.
- A need for derived units (`EUR/kg * kg = EUR`).
- A reported mapping where the gaps above let a wrong unit through in practice.

## Alternatives

- **A separate `UnitValue` type.** It makes the unit impossible to ignore, but every importer would
  have to produce it, every numeric operation would need a second case in the interpreter, encoder
  and runtime, and a plain number would need a conversion before any arithmetic.
- **Units as a record `{value, unit}`.** It changes the payload shape and describes data the source
  does not contain.
