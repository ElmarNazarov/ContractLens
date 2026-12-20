# Decisions: Command line interface

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- **Staleness (§8.5) is one rule for CLI, CI and server.** `contractlens_engine::staleness` marks a stored result stale
  when it was produced under another verifier semantics, by another compiler version, or with another solver name or
  version than the one configured now; the CLI gate also compares IR digests. A compiler-version change counts as
  stale (conservative: the compiler is part of what a proof is bound to, and the server already treated it so). With
  no solver configured the solver comparison is skipped and the gate says so instead of guessing.
- **The default gate is unchanged for stale results:** strict (`--strict` or `policy.strictGate`) fails with 4, the
  default reports `stale: true` and passes. Changing the default waits for an owner decision.
- **No solver is an infrastructure error.** `verify`/`compose` store and print the honest result and exit 5 when the
  verdict is inconclusive only because no solver ran; a validated empirical violation still exits 3 and a verified
  result 0. `--allow-no-solver` marks an intended empirical-only run (exit 4). `bundle replay` refuses to run without
  the solver. A solver that answers unknown or times out stays exit 4.
- **Proof profile files** (`--domain`) merge onto the project profile and reject unknown keys (`INVALID_INPUT`), so a
  typo cannot silently fall back to a default bound.
- **Counterexamples shown are validated.** `counterexample` prints a solver witness only if it is a COUNTEREXAMPLE the
  interpreter replayed (`validated: true`), and otherwise only a validated empirical TESTED_FAIL witness.
- **Cancellation:** SIGINT/SIGTERM (and on Windows Ctrl-C, Ctrl-Break, console close) set a flag the verifier checks
  between obligations; a watchdog kills solver children (Linux), waits up to 5 s for the run to end, holds the store
  lock so no partial write happens, and exits 128+n. A second signal skips the grace period.
- **`doctor`** fails (exit 5) only on required checks: solver present and answering the smoke queries, WASM runtime and
  sandbox self-test, a writable store. A solver version other than the pinned z3 4.13.3, low memory or disk, and
  untested platforms are warnings.
- **`--report <file>`** writes the JSON document (or the error) for CI artifacts; terminal output is unchanged.
- **`mapping suggest --model`** stays refused offline with an honest message (see the known gap).
