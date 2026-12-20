# 003-verifier: Obligations, SMT encoding, witnesses and repairs

## Scope

Each property is a separate obligation (domain_sat, totality, target_validity, collision per preserved path, declared invariants and relations R(x, f(x)), roundtrip, lens laws). Z3 runs as a supervised process; every counterexample is replayed by the interpreter; unsupported fragments are UNKNOWN with separate empirical results.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-18 | Equivalence and loss contract — approved semantic equivalence, preserved/allowed-loss fields, bounds, severity and provenance | covered |
| CL-FR-19 | SMT encoding — exact faithful encoding of certified fragment, declared legal domain and property obligations/solver limits | covered |
| CL-FR-20 | Non-vacuity — prove domain satisfiable or report empty/unknown; cannot get vacuous pass as certification | covered |
| CL-FR-21 | Obligation verifier — totality/range/no loss/collision/roundtrip/lens laws separated, PROVED/COUNTEREXAMPLE/UNKNOWN | covered |
| CL-FR-22 | Counterexample engine — solver witness decoded and independently checked by interpreter, original source refs, minimize within budget | covered |
| CL-FR-23 | Unsupported proof fallback — property-based/differential tests separate tested vs theorem, no upgrading empirical pass to PROVED | covered |
| CL-FR-25 | Multi-hop composition — compose supported typed mappings, check end-to-end preservation and report loss path | covered |
| CL-FR-27 | Candidate repair suggestion — LLM or deterministic templates propose explicit mapping/contract changes, needs review and rerun | covered |
| CL-NFR-01 | Default verify max 60s per obligation, 1GiB solver worker, max 100 obligations/job, total 30 min; report timeout/unknown not pass | covered |
| CL-NFR-03 | Bounded arrays proof max 8 items default, string length 64 in certified proof profile, bounded int/Decimal explicit from schema; user-selected domains noted, not universal | covered |
| CL-T-14 | multi-serial to single loses cardinality; legal witness with 2 values (FR15/22) | covered |
| CL-T-15 | bijective rename+enum/exact scale proves scoped inverse laws and executable samples (FR16/21) | covered |
| CL-T-16 | pending/reserved→active actual collision; no fake inverse (FR16/22) | covered |
| CL-T-18 | approved quotient equality vs prohibited loss, not silently weakening comparison (FR18) | covered |
| CL-T-19 | small finite-domain exhaustive comparison vs SMT encoder all supported ops and guards (FR19) | covered |
| CL-T-20 | empty/contradictory domain never vacuously accepted; unsupported theory UNKNOWN (FR20/21/23) | covered |
| CL-T-21 | SAT witness decode validated by interpreter; invalid model fails consistency and unknown (FR22) | covered |
| CL-T-22 | timeout/unknown not PROVED; property test results separate (FR21/23) | covered |
| CL-T-24 | multi-hop incompatibility composition detects loss in chain and highlights hop (FR25) | covered |
| CL-T-26 | proposed mapping repair requires domain reviewer and rerun, no auto weaker rule (FR27) | covered |

## Known gaps

- The operating-system limits of the solver process (CL-NFR-13) apply on Unix only.
- Witness minimization covers numeric values and list lengths of solver models; string contents,
  optional fields and witnesses found by random testing are not minimized.
- A composition cannot declare a relation between its first input and its last output.

Non-goals and decisions are recorded in `decisions.md`.
