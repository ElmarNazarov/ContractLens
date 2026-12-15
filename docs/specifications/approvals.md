# Approval log (SD-01, SD-09, SD-12)

The maintainer records approvals here, one row each. Agents and CI never add, edit or remove rows
(constitution §9, AGENTS.md); a row written by anyone other than the maintainer is invalid.
`scripts/spec/check.py` reads this table:

- `master-spec` and `constitution` rows: the approved revision is the SHA-256 of
  `docs/specifications/technical-specification.md` (the `specSha256` in `requirements.yaml`) or of
  `.specify/memory/constitution.md`. While the current revision has no row, the gate warns (and the
  `--release` gate fails): the document is a draft (SD-01).
- Requirement rows (`CL-FR-01`, `SD-07`, ...): acceptance of that requirement at a git revision. A
  `traceability.yaml` entry may be `accepted` only with `approvedBy`, `approvedRevision` and a matching
  row here; anything else is reported as an unapproved change (SD-07).

Columns: date (ISO), artifact, revision (full hash or at least 12 hex characters), approver (name or
handle of the maintainer), notes (scope, conditions, link to the review).

| Date | Artifact | Revision | Approver | Notes |
|---|---|---|---|---|
