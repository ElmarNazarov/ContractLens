# Plan: Web UI

- `web/` (Next.js 16, React 19), `lib/messages.json` catalogues
- `web/lib/`: lossless JSON (`json.ts`), API client, TanStack Query hooks (`queries.ts`) and pure view models (verdicts, witnesses, obligations, schema tree, diagnostics, compile output)
- `web/app/components/`: CodeMirror editor, diagnostics list, schema viewer, obligations dashboard, Counterexample Lab, adapter preview
- `web/lib/access.ts`, `contract.ts`, `contractText.ts`, `queries.gov.ts` and `web/app/components/gov/`: governance screens
- Tests: Vitest and Testing Library in `web/tests/unit`, Playwright with axe in `web/tests/e2e`
