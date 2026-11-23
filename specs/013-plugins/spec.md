# 013-plugins: Schema-import plugins

## Scope

Plugins are import-free WASM modules pinned by SHA-256 in the project file, run in the artifact sandbox, and may only return canonical types that the host re-validates.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-35 | Plugin/certification — typed schema import/runtime adapters pinned; unproved plugin op in proof yields UNKNOWN | partial |
| CL-T-31 | provider opt-in policy, unapproved plugin op UNKNOWN and malicious install deny (FR34/35) | covered |

## Known gaps

- CL-FR-35: Schema-import plugins only (sandboxed, digest-pinned). Runtime-adapter plugins and the timeout/cancel/retry parts of the plugin contract suite are not implemented.

Non-goals and decisions are recorded in `decisions.md`.
