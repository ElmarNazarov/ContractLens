# Approval log (SD-01, SD-09, SD-12)

The maintainer records approvals here, one row each. Agents and CI never add, edit or remove rows
(CONTRIBUTING.md); a row written by anyone other than the maintainer is invalid.
`scripts/spec/check.py` reads this table:

- `master-spec` and `constitution` rows: the approved revision is the SHA-256 of the internal
  document, as listed in `specs/revision-manifest.json`. While the current revision has no row, the gate warns (and the
  `--release` gate fails): the document is a draft (SD-01).
- Requirement rows (`CL-FR-01`, `SD-07`, ...): acceptance of that requirement at a git revision. A
  `traceability.yaml` entry may be `accepted` only with `approvedBy`, `approvedRevision` and a matching
  row here; anything else is reported as an unapproved change (SD-07).

Columns: date (ISO), artifact, revision (full hash or at least 12 hex characters), approver (name or
handle of the maintainer), notes (scope, conditions, link to the review).

| Date | Artifact | Revision | Approver | Notes |
|---|---|---|---|---|
| 2026-12-25 | master-spec | 65e3b1f30f2f319a8c11c098e42b4cc78fbc55b0841a5ba5a05a25149934c526 | ElmarNazarov | Current revision |
| 2026-12-25 | constitution | 3fa37aec681c4548f97423e27631039e1863a33264c45dc39e8a7b939254cc43 | ElmarNazarov | Current revision |
| 2026-12-26 | ADR-0005 | b39dfbde34cd962bde1cc8dcd50f3aed2a94d2900a9d35d4d5e2dff0bd60a914 | ElmarNazarov | Accepted; SHA-256 of docs/adr/0005-unit-value.md |
