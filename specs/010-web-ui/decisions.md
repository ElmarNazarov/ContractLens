# Decisions: Web UI

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- pnpm and TanStack Query, as technical specification §6 lists them (no ADR needed). Running
  jobs are polled until a terminal state; mutations invalidate the queries they change.
- Every API response and request body goes through the lossless JSON parser in
  `web/lib/json.ts`: a number that does not survive a round trip through a JavaScript double
  (for example `0.10`, `0.00`, `9007199254740993`) is kept as its exact text.
- Verdicts: a job's `stale`, `staleReason` and `gate` fields from the server are used when
  present. Without them the UI falls back to `staleAt`/`staleReason`, a semantics, compiler or
  solver mismatch against `/v1/toolchains`, and a list bound below the default profile. Stale
  or non-gate-eligible results are never shown in the proved colour.
- The mapping editor is CodeMirror 6, bundled with the app (no CDN, no eval), so it works under
  the existing Content-Security-Policy. Tab leaves the editor.
- Artifact previews fetch at most 4 MiB, decode strict UTF-8 text, show at most 256 KiB in a
  `<pre>` through React, and show binaries (WASM) as digest and size only.
- The synthetic test accepts at most 2000 generated cases and the bounded verify form at most
  20000 samples, the server limits.
- The Counterexample Lab shows only witnesses the interpreter replayed, never invents a
  severity, and says so when the server does not report an intermediate value. Repair
  suggestions can be copied, never applied.
