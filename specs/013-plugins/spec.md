# 013-plugins: Plugins

## Scope

Plugins are import-free WASM modules pinned by SHA-256 in the project file, run in the artifact sandbox, and may only return canonical types that the host re-validates.

Two kinds exist. A schema-import plugin (`kind: Plugin`) turns a schema document into canonical types. A
runtime adapter (`kind: AdapterPlugin`) implements typed, pure operations that a mapping calls with
`op: plugin`.

## Behaviour

- A plugin runs only when the operator declared it, pinned its module digest and granted every capability
  it declares. `schema-import` is the only capability granted by default; `runtime-adapter` needs an
  explicit grant; no other capability exists.
- A `plugin` node names the plugin, the operation, the module digest and the result type. The digest is
  part of the IR digest. Type checking fails when the installed plugin, its digest or its contract differs.
- Every obligation that depends on a plugin operation is UNKNOWN and names the operation. Randomized tests
  run it and are reported separately. A plugin that was denied, cancelled or stopped by a limit produces no
  empirical result.
- Such a mapping cannot be `verified`, and no artifact can be generated from it, with or without approval.
- The module reports its ABI version, name, version and contracts; they must equal the manifest.
- Server plugins come from the operator's configuration. A pin that does not match stops the start-up. The
  API cannot add, upload or select a module.
- `contractlens plugin test` runs the contract suite of either kind from the plugin directory alone.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-35 | Plugin/certification — typed schema import/runtime adapters pinned; unproved plugin op in proof yields UNKNOWN | implemented |
| CL-T-31 | provider opt-in policy, unapproved plugin op UNKNOWN and malicious install deny (FR34/35) | verified |

## Known gaps

- CL-FR-35: Schema-import plugins only (sandboxed, digest-pinned). Runtime-adapter plugins and the timeout/cancel/retry parts of the plugin contract suite are not implemented.

Non-goals and decisions are recorded in `decisions.md`.
