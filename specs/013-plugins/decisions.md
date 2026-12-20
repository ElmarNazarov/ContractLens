# Decisions: Plugins

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- **Runtime adapters are mapping operations.** The spec asks for "typed runtime adapters" and for UNKNOWN on
  an "unproved plugin op in proof". Both follow from one node, `op: plugin`, evaluated by the interpreter.
- **UNKNOWN is decided before encoding.** The check looks for plugin nodes anywhere in the functions an
  obligation speaks about, also in branches that can never run. This is coarser than necessary, and no
  simplification in the encoder can prove around it. The encoder refuses the node as well.
- **The pin is in the mapping and in the project.** The project pin is the operator's permission; the digest
  in the mapping binds results to one build. Updating a plugin therefore makes earlier results stale.
- **The module describes itself.** The pin covers the module only, so it reports its name, version and
  contracts and the host compares them with the manifest.
- **No plugins in artifacts.** Generated artifacts are import-free and self-contained; linking a second
  module would need a new artifact ABI. `compile` refuses such a mapping with `UNSUPPORTED`.
- **Interrupted is not failed.** Denied, mismatched, cancelled and over-limit calls depend on the
  environment. They remove the empirical result instead of counting as a counterexample. A refusal, a crash
  or an ill-typed result depends on the input only and does count.
- **The server loads plugins once.** They are read and checked at start-up; a changed file needs a restart.
- **Plugin files are regular files.** Symbolic links are refused, so a mounted Kubernetes ConfigMap, which
  uses links, cannot serve as a plugin directory.

## D-013-01: Plugin guides (CL-FR-35, spec §17.2)

Schema-import plugins are documented in [`docs/guides/plugins.md`](../../docs/guides/plugins.md), with
`plugins/avro` as the reference plugin; runtime adapters in
[`docs/guides/plugin-adapters.md`](../../docs/guides/plugin-adapters.md), with `plugins/gtin`.
