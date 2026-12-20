# Decisions: ContractLensBench

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## D-012-01: Schema format cases are separate groups

The 100 core cases and their holdout stay unchanged, so results remain comparable. The schema format
cases follow them in groups named `formats_*` with the proportions of spec §12 and the same holdout rule
(every third case of the generated order). Templates rotate from format to format, because a fixed
order would put the same templates of the same formats in the holdout.

## D-012-02: Identifiers and text in format cases

GraphQL `ID` and CSV `id` import as the canonical identifier type. An identifier is never empty and text
does not become one implicitly (CL-T-11), so the JSON side of these cases declares `minLength: 1` and
uses `cast_exact`. With a plain string on the JSON side a bijective label would be wrong: the empty
string has no preimage.

## D-012-03: What the rename baseline may claim

Baseline (a) copies fields without conversion. A validation failure counts as a found defect only when
every output of the mapping is a copied field. In the other cases the failure shows a missing conversion,
so they are reported as not expressible instead of as detections or false alarms.

## D-012-04: Suggestions off and on

The comparison uses the trust rules of the server for provider output: requested targets only, offered
evidence only, no declared loss, each candidate type-checked on its own, exact deterministic candidates
never displaced. The provider is a script inside the runner, so the run stays offline and repeatable. The
result is labelled `harness-check`; a claim about a model needs a recorded run with that model.
