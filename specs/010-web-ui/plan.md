# Plan: Web UI

- `web/` (Next.js 16, React 19), `lib/messages.json` catalogues
- `web/lib/`: lossless JSON (`json.ts`), API client, TanStack Query hooks (`queries.ts`) and pure view models (verdicts, witnesses, obligations, schema tree, diagnostics, compile output)
- `web/lib/queries.flow.ts`, `drift.ts`, `composition.ts`, `fieldGraph.ts`: queries and view models of the analysis screens
- `web/app/components/`: CodeMirror editor, diagnostics list, schema viewer, obligations dashboard, Counterexample Lab, adapter preview, drift result, composition form and chain, field graph, pager
- `web/lib/access.ts`, `contract.ts`, `contractText.ts`, `queries.gov.ts` and `web/app/components/gov/`: governance screens
- Tests: Vitest and Testing Library in `web/tests/unit`, Playwright with axe in `web/tests/e2e`
