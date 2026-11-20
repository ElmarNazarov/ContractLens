# ContractLens Constitution (draft, pending owner approval — SD-01)

1. Expected behaviour comes from approved contracts and invariants, never from LLM text or incidental code. Unknown is reported as UNKNOWN / BLOCKED.
2. AI proposes structured, provenance-carrying suggestions; the deterministic type checker, solver and human reviewer decide. No approval bypass.
3. Contract-first: REST/CLI/MCP, schemas, events and bundle formats are versioned contracts.
4. Test-first for algorithms, security checks, state machines and bug fixes (Red → Green → Refactor).
5. Reproducibility: immutable inputs, digests, pinned toolchains, offline replay.
6. Privacy and security by default: least privilege, no secrets in prompts/telemetry/artifacts, deny complement storage by default.
7. No infrastructure for its own sake; ADR only on measured need.
8. No fabricated approvals, thresholds, benchmark numbers or hidden scope changes.
9. The maintainer owns acceptance; CI and agents never simulate independent human approval.
