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
- The field graph is drawn from the canonical mapping document (`spec`) of the approved revision:
  REST returns that operator tree, not the compiled transform IR. The list of preserved paths comes
  from the obligation plan of the version, so it is the compiler's list, not the browser's.
- The states of the graph come from one verification job: the newest current one, else the newest.
  An approved equivalence or tolerance has its own state and is not shown in the proved colour.
- The graph is an SVG between two lists of buttons with fixed row heights and no library. It is
  hidden from assistive technology; the tables below carry the same fields, states and links.
- The hop that loses information is read from the verifier's explanation (`first lost at hop N of
  M`). When it is absent, the screen says that the hop was not reported instead of guessing.
- A severity the UI does not know is shown as "verify again", never as harmless.
- The contract editor works on the server's parsed `spec` of a saved revision, rewrites only the
  changed top-level sections (`preserve`, `lossPolicy`, `complement`) and leaves every other byte
  of the text alone. Comments inside a rewritten section are listed before saving. A text whose
  sections cannot be located exactly is refused and edited as text. After saving, the server's
  reading is compared with what was entered, and a difference is reported.
- The weakening preview follows `crates/core/src/weakening.rs` (a unit test keeps the kinds equal);
  the server's comparison at approval is the binding one. Domain rules the server does not
  compare (`closed`, `decimalScale`, `minMinor`, `maxMinor`) are shown as "check by hand".
- An approval is never drawn in the proved colour: it is a decision, not a proof.
- A policy change that relaxes a safeguard needs an explicit confirmation and carries the policy
  version it was based on, so a concurrent change is refused with 409.
- A service principal token is held in component state only until it is dismissed: no query or
  mutation cache, URL, log or browser storage.
