# Analyze: Plugins

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-35, CL-T-31

## Conflicts between the Master spec and the implementation

- Spec §17.2 names runtime-adapter plugins and a timeout/cancel/retry contract suite; only schema-import plugins exist (CL-FR-35 gap).

## Open assumptions

- Installing a plugin is a trusted-admin action (digest pin in the project file).

## Unresolved items carried by the RTM

- CL-FR-35 (implemented): Schema-import plugins only (sandboxed, digest-pinned). Runtime-adapter plugins and the timeout/cancel/retry parts of the plugin contract suite are not implemented.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
