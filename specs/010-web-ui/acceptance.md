# Acceptance: Web UI

Run:

```
cd web
pnpm install --frozen-lockfile
pnpm typecheck && pnpm test && pnpm build
pnpm exec playwright install chromium        # once per machine
pnpm test:e2e
```

`pnpm test` runs the Vitest unit and component tests (`tests/unit`). `pnpm test:e2e` starts
`next start` and runs Playwright with axe in English and Russian: the `screens-*` projects use
recorded API responses; the `walkthrough-*` and `live-*` projects need `contractlens-server` in
personal mode at `CONTRACTLENS_API_URL` (default `http://127.0.0.1:8080`) with the solver available;
the `team-*` projects start a second server in team mode from the binary named by
`CONTRACTLENS_SERVER_BIN` (with `contractlens_runtime.wasm` beside it), with tokens generated for
the run.

Evidence per requirement is listed in `specs/traceability.yaml`. Acceptance is recorded by the maintainer, not by CI or agents.
