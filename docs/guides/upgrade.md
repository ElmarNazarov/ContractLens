# Upgrade ContractLens

ContractLens is pre-release (0.x). Any release may change behaviour, and every upgrade can change
verification results. Treat an upgrade as a reviewed change, and follow the steps below.

## What an upgrade can change

| Part | What happens | What to do |
|---|---|---|
| Solver or encoder | Results record the solver identity. The strict gate flags a result as stale (exit 4) when the mapping or schemas change. It does not flag a toolchain change. | Re-run verification after every upgrade, before gating. |
| WASM runtime | Adapters pin the runtime digest. A new runtime has a new digest. | Recompile adapters. Bundles keep the digest they were built with. |
| DSL `apiVersion` | Only `contractlens.io/v1` exists. A future version would be listed in the release notes. | Mappings with an unsupported `apiVersion` are rejected, never reinterpreted. |
| REST API | v1 is additive-only. Breaking changes need a new version (spec §9). | Check `schemas/openapi.json` in the release diff; the other files in `schemas/` do the same for documents and MCP tools. |
| PostgreSQL schema | Migrations are additive (`CREATE ... IF NOT EXISTS`, `ADD COLUMN IF NOT EXISTS`). The applied version is recorded in `cl_schema_version`. | Back up first. Migrations run when the API starts. |
| Signed bundles | The manifest format is v1. Older bundles keep verifying with their trusted key. | Keep the trusted public keys of past releases. |

## Steps (team stack)

1. Read the release notes and the `CHANGELOG.md` diff.
2. Verify the release (see [install.md](install.md#verify-a-release)).
3. Back up while the stack is up:

   ```sh
   scripts/backup.sh backups/pre-upgrade
   ```

   This writes `contractlens.dump`, `data.tgz` and their `SHA256SUMS`.
4. Upgrade the images: `docker compose -f deploy/compose/docker-compose.yml up -d --build`, or with Helm,
   `helm upgrade contractlens deploy/helm/contractlens -f <release image values>`.
5. Check `curl -fsS http://127.0.0.1:8080/health` and `contractlens doctor`.
6. Re-run verification for the mappings your gates depend on. A stale result is not a pass.
7. If something is wrong, restore and go back to the previous images:

   ```sh
   scripts/backup.sh --restore backups/pre-upgrade
   ```

## Local CLI

Rebuild the CLI and the WASM runtime from the new revision, then run `contractlens doctor`. Results in
`.contractlens/` from the old toolchain are not marked stale automatically. Re-run `contractlens verify`
before gating.

## Not covered yet

- No upgrade between two published releases has been tested yet, because none exists. The first
  release must add an automated upgrade test (old stack, backup, new stack, re-verify).
- RPO/RTO of backup and restore have not been measured (CL-NFR-21).
