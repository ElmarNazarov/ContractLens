# Decisions: Deployment and CI

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- The WASM runtime of a release is built once on Linux. The macOS and Windows CLI bake in the same digest and
  ship the same module, so every platform refuses any other runtime (CL-FR-39).
- Release images are Linux x86_64 only, the reference platform. The images that were scanned are the ones that
  are pushed; they are not rebuilt in the publish job.
- Python and npm packages are release files covered by the signed `SHA256SUMS`. Publishing to PyPI or npm is a
  separate maintainer decision and is not automated.
- Runtime images hold no package installer. The web image copies only the `node` binary onto
  `debian:trixie-slim`; the Python images copy a virtual environment installed from `uv.lock`.
- Every CI job that runs the server or the CLI sets `CONTRACTLENS_SOLVER` to the pinned Z3 4.13.3 and first runs
  `.github/scripts/check-solver.sh`. A missing solver stops the job there instead of showing up as failed tests.
- The web SBOM comes from syft on `pnpm-lock.yaml` and includes development dependencies, because pnpm 10 has no
  SBOM command. The image SBOM lists what is shipped.
- `nightly.yml` warns while `scripts/test-s3.sh` or `scripts/restore-drill.sh` is absent. Once a script is in the
  repository, any failure fails the run.
