# ContractLensBench results

| metric | value |
|---|---|
| cases | 226 |
| label agreement | 226/226 |
| false PROVED | 0 |
| validated counterexamples | 97/97 |
| holdout resolved (eligible) | 68/68 |
| inconclusive cases | 12 |
| wall time | 27.9 s |

## Baselines

Same cases, schemas and 2000 samples; only the verifier uses the solver.

| approach | counterexample cases found | valid cases accepted |
|---|---|---|
| field rename + schema validation | 30/77 | 36/66 |
| property tests only | 77/77 | not proved |
| typed SMT verifier | 77/77 | 66/66 proved |

A rename cannot express 47 of the counterexample and 30 of the valid mappings.

## Suggestion harness check

Scripted local provider (`fake-scripted`), no model: this checks the off/on comparison and says nothing about the quality of AI suggestions.

| | off | on |
|---|---|---|
| cases | 66 | 66 |
| drafts that type-check | 6 | 65 |
| drafts verified | 0 | 65 |
| entries to edit to reach the reference mapping | 108 | 14 |
| provider candidates rejected | 0 | 66 |
| provider calls | 0 | 66 |
