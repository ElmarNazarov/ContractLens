# ContractLens — полное техническое задание от нуля до GA

**Рабочее название:** ContractLens — Verified Semantic Integration Compiler  
**Tagline:** Compile integration mappings. Find semantic loss with counterexamples.  
**Редакция:** 1.0-draft · 20.12.2026. **OSS license proposal:** Apache-2.0; confirm owner before publication. Самостоятельное приложение и компилятор/SDK, локально или self-hosted; CLI, REST, Python/TypeScript SDK, MCP, Web UI. Rust compiler + isolated SMT verifier + Python AI + Next.js. Не зависит от BugClone, RolloutLab или StateForensics. 

## 0. Полнота и конечная поставка

§1–5 цели, scope, сценарии, требования; §6–10 стек, архитектура, формальные контракты, compiler, interfaces; §11–14 security, тесты, эксплуатация, риски; §15 весь roadmap; §16–18 обязательный SDD, engineering standards и окончательная приёмка. Все CL-FR-01–39, CL-NFR-01–22, CL-T-01–34 и SD-01–12 обязательны для первого полнофункционального релиза. Intermediate alpha/beta/RC не финал. Точное pinning/tool compatibility — результаты этапа 0, не обещание фактического текущего поведения. Утверждение чисел benchmark и профилей требует реальных испытаний.

## 1. Проблема и продуктовая гипотеза

Интеграция между двумя системами часто выглядит как набор mappings одного JSON в другой. Но совпадение типов и schema validation не гарантирует сохранение смысла данных: два статуса схлопываются в один, decimal округляется, денежная сумма переходит в integer cents без валюты, связи many-to-one теряются, timestamp с timezone превращается в local date, отсутствующее поле и null считаются одинаковыми, external ID имеет ведущие нули. Двусторонние синхронизации затем перезаписывают исходную информацию. Такие дефекты не ловятся обычным "API returned 200".

**ContractLens** — compiler of integration specifications: импортирует schemas/interfaces/selected examples, LLM предлагает семантическое соответствие с вопросами и источниками; человек утверждает business meaning; compiler превращает mapping в typed, versioned deterministic DSL/IR; verifier проверяет сохранение объявленных свойств, domain validity, reversible/lens laws, collision / information loss и multi-hop drift в поддерживаемом фрагменте. При невозможности предоставляет конкретный counterexample или UNKNOWN. Runtime transpilation/portable artifacts + test harness можно использовать без LLM. Main deliverable — Integration Contract Bundle (schemas, mapping, proof obligations, proof status, counterexamples, tests and adapter code/artifact, exact runtime limits).

### 1.1. Prior art; проверяемая дифференциация

| Аналог | Область | Чем проверять нашу гипотезу |
|---|---|---|
| Fidelis https://github.com/NGdust/fidelis | AI proposes YAML mapping then deterministic validated parsing | двунаправленный mapping, явный loss budget и proof obligations+counterexamples |
| LinkML-Map https://github.com/linkml/linkml-map | декларативные преобразования между models, некоторые reversible mappings | scoped SMT proof and executable SDK plus diagnostics for information loss |
| LensSynth https://github.com/amiltner/LensSynth | исследовательский синтез lenses | практические API/schema formats, contracts, LLM suggestions, reproducible CI and adapters |
| BiJect https://github.com/ZouhaierBrahmia/BiJect | bidirectional JSON Schema designs (research) | более общий supported typed mapping DSL со строгими бизнес-инвариантами и lossy-policy |
| Paganel https://github.com/stanstork/paganel | migration engine with cryptographic row verification | semantic mapping verification, not only same recorded data after write |
| API schema mapping skill https://github.com/dungnotnull/api-schema-mapping-integration-agent-skill | AI mapping OpenAPI/GraphQL | executable bounded formal fragment, concrete loss witnesses and deterministic compiler |

Не заявлять новое изобретение lenses/program synthesis/SMT или отсутствие аналогов. Оригинальность продуктового сочетания должна быть подтверждена benchmark/пилотами. Stage 0: 5–10 interview integration engineers; 3 synthetic/public integration scenarios с различными unit/enum/identifier/cardinality, сравнение simple field mapping/schema validation, existing DSL vs verified counterexamples. Go/no-go: обнаруживается реальная semantic loss, которую schema validation пропускает; минимальный witness independently accepted by interpreter. Для произвольного кода proof невозможен в общем случае. 
Рабочий пример ERP ↔ 1C, generic OData mock только legal fixture; проект не ERP/ETL/financial advisor replacement.

## 2. Конечная support matrix и ограничения

| Слой | Certify at GA | Explicit limitation |
|---|---|---|
| Input schemas | JSON Schema Draft 2020-12 declared subset, OpenAPI 3.0/3.1 HTTP payload schemas, GraphQL SDL typed objects/enums, PostgreSQL/MySQL DDL type/constraints subset, OData v3/v4 metadata subset, CSV typed header/sample inference | references resolved only local/approved, version and unsupported constructs explicit; schema inference is hypothesis |
| Representations | JSON objects/arrays, typed tabular rows (CSV/Arrow optionally), scalar/event payloads with explicit unit/format annotations | no arbitrary executable XML/XSLT, regex/template external IO, unknown arbitrary protobuf or custom types |
| Domain types | bool, bounded int, exact scaled Decimal, enum, string (finite alphabet/length for proof, arbitrary string runtime with constraints), nullable, missing, record, bounded vector, explicit reference IDs, timestamps normalized with timezone policy | binary floating, arbitrary precision division, regex features, unbounded graphs/collections, complex calendars may execute in checked subset or unsupported; no silent proof extension |
| DSL | typed pure transforms, rename/project/construct, exact unit scaling, approved rounding, enum total/partial mapping, explicit default/missing policy, conditional, bounded list reshape, explicit aggregation/loss, keys/join with declared bounds | no eval, shell, network, randomness/time global, arbitrary plugin solver proof |
| Modes | one-way preserve selected information, bijective reversible transformation within domain, stateful lens with retained complement/version, lossy mapping with approved loss contract | unrestricted inverse cannot be promised; complements protected under policy, never hide loss |
| Verification | static type/coverage, bounded SMT Z3 for documented supported fragment, constructive counterexamples validated by interpreter, property test/fuzz and differential runtime for unsupported proof fragment | PROVED only for exact declared obligation/domain and sound encoding; solver UNKNOWN timeout not passed |
| Artifacts | interpreter Rust CLI/library, WASM compiled certified subset, Python/TS generated wrapper/native adapter packages for example systems; mapping/tests/report/manifest | not universal code generation in all languages; use shared semantics, generated adapters do not auto-call live API |
| Adaptation | example REST/OData schema adapter, local fixture HTTP gateway, source/target mock contract; CI schema drift comparison and mapping version | no production write/deploy, no general integration-platform orchestration |
| AI | local compatible model, optional external opt-in model; semantic suggestions and repair candidate; deterministic pipeline with model disabled | no secrets/raw customer examples to cloud, AI not oracle |
| Delivery | Linux x86_64 reference, macOS arm64 and Windows toolchain smoke; OCI service/Compose and Helm lab/team; CLI/API/SDK/MCP/UI | infrastructure for isolated compile/test only; offline compile/execute with cached deps after approved spec |

No-goals: prove general arbitrary programs, infer unique business intent from field names, semantic equivalence of all date/time/currency/units without approved relation, act as integration runtime external scheduler, automatically transmit live ERP/payment/shipment datasets, retain sensitive complement by default, auto-merge or publish generated code. Production adoption user-controlled; release provides deterministic offline adapter output, never instructs blind real write. No external SaaS account required for reference demos (OData mocked), live third-party compatibility documented separately. 

## 3. Scenarios and users

Owner authorizes schemas/samples/model context, project roles and scope. Integration engineer creates mapping and transformation DSL; Domain reviewer confirms terms/units/identity, tolerances and allowable losses; Verification reviewer checks obligation evidence, generated counterexamples & proof scope; Operator controls solver/workers/quotas, not raw data access; CI/MCP principal scoped compile/test only. 
S1: ERP order status PENDING and RESERVED map to accounting ACTIVE. Forward transformation valid target enum, but inverse cannot distinguish two source cases. ContractLens generates collision witness (PENDING, RESERVED). If status must be retained, reject loss; suggest explicit additional metadata/complement approved by owner, or treat only "active category" as expected equivalence after reviewing. Never invent target field that API won't accept or silently store private complement.
S2: 1C OData source amount decimal(15,3) vs other API integer cents with decimal(12,2) semantic. 1.005 and 1.004 may become same target under specified rounding; preserve currency and exact amount only if defined domain supports scaling. Report exact minimal witness and rule or explicit allowed rounding tolerance. Exact decimal arithmetic, no floating rounding ambiguity. No tax or accounting decision, user defines desired semantics.
S3: source item list multiple serials, target one serial field. Counterexample two distinct serials within legal dataset; constraint cardinality <=1 can make mapping provable only within that declared restricted domain. Otherwise reject or allowed side metadata per policy. 
S4: renaming nested fields with enum bijection and exact integer unit conversion: proof round-trip and invariant for bounded domain; no LLM required for compile+execute; generated adapters consistent. 
S5: source null, absent, empty string become empty string in target: three distinct values must be distinguished if preservation required, exact loss witness; approved normalization equivalence can choose to collapse. 
S6: time ISO timestamp with offset vs target date: time precision loss, DST ambiguous, support only explicit normalization/tz rule; unmodeled time conversions cannot be SMT proved. 
S7: multi-hop source→middleware→target→source; individual allowed conversions cause combined loss of required semantic property; compose IR where supported and verify end-to-end domain; unsupported hop yields UNKNOWN not proof transitive. 
S8: new schema versions change enum or scale; CI compare contract/solver conditions and run regression witness; output widened/narrowed mapping impact, no automatic schema update. 
S9: user provided existing mapping as typed DSL or importable JSON mapping, normalize to IR; unknown arbitrary code is opaque runtime adapter and empirical tests only.
S10: project privacy: schema includes PII field, do not expose samples in model by default; synthetic witness and approved complement; revoke access and sanitize export.
S11: MCP client requests candidate mappings, obtains obligation state/counterexample, approves only through reviewer workflow; cannot bypass policy or auto-deploy.
S12: CLI verify/compile bundle from repo, publish code to user local output sandbox, execute reference roundtrip without provider, matching deterministic outputs.

### UX
Project Builder source/target schema import, format viewer with annotated constraints and unsupported paths; Semantic Mapping Studio side-by-side field graph and mapping decision provenance/approval; DSL editor with syntax, source locations, diagnostics, no arbitrary script executor; Obligations dashboard status by theorem/scope, model checking limits/assumptions and unsupported fragment; Counterexample Lab displays minimal structured witness, source→target→back and exact loss; Policy/Complement editor for allowed loss, equivalence, residual storage rights and retention; Compile & adapter output safe preview/checksum, run synthetic test; Drift/Composition view compares revisions and multi-hop preservation, CI gate status; Bundles/export and docs; team audit and quota/connector configuration. Keyboard navigation, understandable error locations, no proof green when unknown, English/Russian UI. Formal verification results distinguish proof vs tests explicitly.

## 4. Functional requirements

| ID | Requirement | Acceptance criterion |
|---|---|---|
| CL-FR-01 | Project/roles/policies | cross-project schema/mapping/result/download auth deny |
| CL-FR-02 | Immutable schema catalog | hash source schema and version, source URI scope; resolve refs only authorized |
| CL-FR-03 | JSON Schema and OpenAPI import | normalized typed shapes, supported constraints, unknown constructs flagged, source locations |
| CL-FR-04 | GraphQL SDL import | objects/enums/nullability/list variants, recursion unsupported unless bounded |
| CL-FR-05 | DDL import | Postgres/MySQL declarative types/constraints subset, no SQL execution |
| CL-FR-06 | OData and tabular adapters | approved metadata and declared CSV types, examples, no network implicit |
| CL-FR-07 | Canonical type system | missing vs null, exact decimals, enum, unit dimensions, IDs, records/bounded arrays and constraints |
| CL-FR-08 | Semantic annotation | field domain/unit/identity/authority/provenance and approved equality relation |
| CL-FR-09 | AI mapping proposals | structured candidate AST + source refs/evidence/questions, typed validation, provider-off mode |
| CL-FR-10 | Mapping registry | versioned editable spec, direction/mode, allowed loss, intended invariant, approval and schema revision |
| CL-FR-11 | DSL parser | grammar, AST, diagnostic path/span, complexity limits, no arbitrary eval |
| CL-FR-12 | Type checker | source/target compatibility, totality/exhaustiveness, explicit narrowing/conversion, no implicit unsafe casts |
| CL-FR-13 | Canonical IR and interpreter | deterministic pure evaluation, canonical error codes/effect-free semantics and source span |
| CL-FR-14 | Numeric/unit semantics | exact scaled integers, explicit bounds/rounding mode, overflow checked, units/rates declared |
| CL-FR-15 | Record/enum/list semantics | field coverage, missing/null/default, explicit cardinality and list/aggregation order |
| CL-FR-16 | Inverse synthesis | generate inverse only from supported reversible transforms/domain; else collision or unknown |
| CL-FR-17 | Complement/lens mode | explicit approved residual fields/state version, put/get semantics, privacy retention; no hidden loss |
| CL-FR-18 | Equivalence and loss contract | approved semantic equivalence, preserved/allowed-loss fields, bounds, severity and provenance |
| CL-FR-19 | SMT encoding | exact faithful encoding of certified fragment, declared legal domain and property obligations/solver limits |
| CL-FR-20 | Non-vacuity | prove domain satisfiable or report empty/unknown; cannot get vacuous pass as certification |
| CL-FR-21 | Obligation verifier | totality/range/no loss/collision/roundtrip/lens laws separated, PROVED/COUNTEREXAMPLE/UNKNOWN |
| CL-FR-22 | Counterexample engine | solver witness decoded and independently checked by interpreter, original source refs, minimize within budget |
| CL-FR-23 | Unsupported proof fallback | property-based/differential tests separate tested vs theorem, no upgrading empirical pass to PROVED |
| CL-FR-24 | Test generator | synthetic edge fixtures and roundtrip/invariant regression tests derived from rules/witness |
| CL-FR-25 | Multi-hop composition | compose supported typed mappings, check end-to-end preservation and report loss path |
| CL-FR-26 | Schema drift analysis | compare revisions, impacted paths/obligations, regenerate/retire stale proof, CI status |
| CL-FR-27 | Candidate repair suggestion | LLM or deterministic templates propose explicit mapping/contract changes, needs review and rerun |
| CL-FR-28 | WASM backend | compile certified DSL subset, deterministic ABI, fuel/memory limits, no external imports or secrets; interpreter parity tests |
| CL-FR-29 | Python/TS adapter generation | typed stubs/wrappers generated from IR/runtime with tests, exact behavior and no live side effects |
| CL-FR-30 | Contract bundle | schemas/spec/IR/obligations/status/witness/tests/artifacts hashes/manifest, import safe, verify offline |
| CL-FR-31 | CLI/REST/SDK | inspect/plan/verify/compile/test/bundle/drift jobs typed scopes |
| CL-FR-32 | Web UI | mapping/invariant/diagnostic/counterexample/compile/review screens accessible |
| CL-FR-33 | MCP | typed read/verify/compile jobs, approval, references, no external calls or production mutation |
| CL-FR-34 | Provider policy | local/default off, external opt-in redaction, structured outputs and source validation |
| CL-FR-35 | Plugin/certification | typed schema import/runtime adapters pinned; unproved plugin op in proof yields UNKNOWN |
| CL-FR-36 | CI integration | GitHub/GitLab contract drift/regression gate, signed/scoped webhook, no unapproved PR publish |
| CL-FR-37 | Data governance | PII sample classification, complement field control, retention/revoke/audit export, no leak |
| CL-FR-38 | Team and execution | OIDC, scoped jobs, quotas, isolated solver/WASM, Helm/recovery/backup |
| CL-FR-39 | GA | proof soundness and differential benchmark, all supported scope, signed artifacts, docs/setup |

## 5. NFR targets

| ID | Target / gate |
|---|---|
| CL-NFR-01 | Default verify max 60s per obligation, 1GiB solver worker, max 100 obligations/job, total 30 min; report timeout/unknown not pass |
| CL-NFR-02 | Parse max 10MiB schema, 1000 nodes default, bounded ref depth 32, cycles detected; larger caps approved, no uncontrolled expansion |
| CL-NFR-03 | Bounded arrays proof max 8 items default, string length 64 in certified proof profile, bounded int/Decimal explicit from schema; user-selected domains noted, not universal |
| CL-NFR-04 | Compiler/interpreter deterministic IR/artifact IDs with same versioned spec, schemas, compiler build and pinned target |
| CL-NFR-05 | No false PROVED on curated counterexample/unsupported/empty domain suite; negative controls |
| CL-NFR-06 | Witness interpreter validates 100% reported COUNTEREXAMPLE; solver-specific malformed/undecodable result UNKNOWN |
| CL-NFR-07 | Small typed parse/check p95 ≤1s 1000-node fixture 8vCPU/32GiB reference, solver measured separately |
| CL-NFR-08 | At least 90% of eligible restricted synthetic transformation obligations resolved proof or validated counterexample within locked budget; report unknown |
| CL-NFR-09 | Runtime exact value/error parity interpreter vs WASM vs generated wrappers, 100% curated and property test corpora |
| CL-NFR-10 | Reference compile target ≤10s small mapping excluding dependencies, cache/cold reported |
| CL-NFR-11 | Reference transform workload ≥10k 1KiB records/s Rust native batch, exact decimal and 20 fields, 8vCPU, publish WASM/wrapper separate metrics |
| CL-NFR-12 | No runtime network/model dependency for accepted compiled adapter and verification bundle cached |
| CL-NFR-13 | CPU/memory/fuel/time/size cap and interrupt for solver/guest, graceful typed failure |
| CL-NFR-14 | No leaked raw source info/complement/credentials to AI/output/logs, positive privacy canaries and negative tests |
| CL-NFR-15 | API metadata p95 ≤500ms with 50 concurrent clients; 20 admitted small verification jobs cluster reference, fair queue |
| CL-NFR-16 | Worker restart recover≤5m, idempotent steps and no ambiguous proof commit, cleanup |
| CL-NFR-17 | Source+mapping+proof scope digests and revocable approval; schema drift invalidates linked proof |
| CL-NFR-18 | ≥85% branch coverage target critical grammar/type/encoding/authority/security, property and differential mandatory |
| CL-NFR-19 | Keyboard usability, readable span, graph and counterexample; English/Russian UI |
| CL-NFR-20 | No unresolved critical/high applicable security issues, SBOM/license scan, signed artifacts |
| CL-NFR-21 | Reference persistent team backup RPO≤15m/RTO≤2h measured restore, replay proof metadata |
| CL-NFR-22 | Clean install/runtime docs and compatibility matrix, exact flags/proof domain documented |

## 6. Architecture and technology choices

**Rust** primary: compiler parser (handwritten or chumsky/pest selected after grammar spike), serde, AST/typechecker/diagnostics/canonical IR/interpreter, exact rational/scaled decimal (num-bigint or bounded checked i128 with explicit limits; choose representation and prove semantics), graph (petgraph for composition), proptest, WASM code generation using wasm encoder or Rust-generated module in restricted stable backend (choose based on parity stage 12), Wasmtime embedding for isolated runtime, no WASI rights by default in generated pure modules. Z3 verifier separate process/service with versioned SMT-LIB2 encoding or vetted pinned binding, time/memory enforced. Trusted verifier checks decoded witness through interpreter; formal proofs claim relative to encoding, regression check translation against enumerated finite tiny spaces. Not claim proof certificate independently checked unless implemented; store solver input/result and exact solver version. 
**Go** or **Rust** control plane choice: Rust axum + tokio, sqlx/PG, tower auth middleware; keep Rust main language rather than additional Go service. Async job durable DB state+outbox, leases; Temporal optional only if stage 0 selects proven SDK/service boundary. Use **Python** FastAPI/Pydantic AI suggestion worker (optional) with local compatible provider and consented adapters; no privileged tools and no solver authority. Next.js React TS with code/schema editor and graph, TanStack Query; official MCP SDK supported stable (Python for local bridge MCP→core API/CLI if no Rust SDK compatible). CLI clap; Python package using pure typed wrapper to native binary/WASM runtime as certified, TS npm wrapper with Wasmtime/JS WebAssembly host for supported ABI, avoid divergent handwritten generated semantics. PostgreSQL metadata, S3/local CAS, no mandatory Kafka/ClickHouse. 
Docker Compose for local/team; Helm dedicated bounded solver/runtime workers and security profile. OTel/Prometheus/Grafana, GitHub/GitLab CI; cargo fmt/clippy/test, proptest fuzz parser, pytest/Ruff/mypy, Vitest/Playwright; Rustup/lockfiles, uv, pnpm, SBOM signature. Exact selected major/patch versions and test matrix pinned stage 0; Rust edition 2024 baseline, Python >=3.12 baseline, Node stable LTS. No cloud account required, offline compiler from local schemas spec.
 
```mermaid
flowchart LR
  U[CLI / Web / MCP / CI] --> A[API / project policies / jobs]
  A --> I[Bounded schema importers]
  I --> S[Canonical schema IR]
  S --> M[Approved semantic mapping]
  AI[Python AI proposals] --> M
  M --> C[Rust DSL parser and type checker]
  C --> IR[Canonical transform IR]
  IR --> V[Obligation generator + isolated Z3]
  V --> W[Interpreter witness validation]
  IR --> R[Reference interpreter / WASM backend]
  W --> G[Verification status and test fixtures]
  R --> T[Adapter wrappers + differential tests]
  G --> B[Signed contract bundle]
  T --> B
  A --> PG[(PostgreSQL + CAS refs)]
```

Boundaries: untrusted schemas/mappings/examples parsed with size/depth/time limits, no remote refs unless allowlisted reviewed fetcher (not solver/AI). AI sees approved redacted schema/semantic context, sends suggestions as DSL AST, never executes. Trusted compiler handles pure data; solver child isolated with resource caps, no host access. Generated artifact executes pure transformation only; IO user host adapter supplied separately, never stored live credentials. No network from WASM. Team compilation API jobs durable and idempotent; local CLI pure offline bypasses control plane but still applies bounded parser/interpreter and policies. 
Internal contracts: SchemaImporter.Parse(bytes, sourceFormat, profile, budget)→SchemaIR/diagnostics; Semantics.Review(annotations, scope)→approved revision; MappingParser.Parse(text, budget)→AST/spans; TypeChecker.Infer(AST, schemas, contract)→TypedIR/error; ObligationBuilder.Generate(IR, domain, loss policy)→TypedObligations with encode status; Solver.Run(SMTLIB, resource profile)→SAT/UNSAT/UNKNOWN + model; WitnessValidator.Run(original domain, witness, interpreter)→CheckOutcome; Compiler.Compile(verified typed IR/approval policy, target)→artifact+runtime manifest; Diff.Compare(versions, rules)→affected obligations; Bundle.Export(approved spec, results, code, policy)→digest and signature. Every relevant public proof claim includes artifact reference and exact obligation version.

## 7. Canonical schema/DSL and metadata

PostgreSQL entities:
- projects, membership, policies/version/hash, approval_requests (action,target digest,owner,expires), service principals, integration refs, artifacts(classification,CAS hash,len,expiry,ACL), audit_events
- schemas (logical namespace,name,format), schema_revisions (source digest, format version, parse limits, IR ref, diagnostics ref), annotations (semantic units, identity, meaning, provenance, authority, domain rules, reviewer/version)
- mapping_specs (source schema rev, target rev, mode,dsl ref, loss contract ref, version, approved content digest), mapping_revisions, transform_irs, obligations (id/property/domain/profile/encoding checksum), verification_jobs, obligation_results(solver/version,status,timeout,model ref), witnesses (values refs, interpreter evidence, valid minimized flag), empirical_tests and suite_results
- compilation_jobs (IR hash,target profile, approval_ref, result), runtime_artifacts (digest, exact backend/ABI), generated_adapters, bundle_refs, drift_reports, composition_graphs, plugin_installations, schedules, outbox, worker_leases. Unique metadata state transitions by project/job/attempt; immutable accepted revisions; proof stale on changed schema/annotation/loss/solver semantics/IR/backend version; historical proofs retained separately. CAS large raw/compiled artifacts and SMT files; PII classifications and export limits. SQLite local cache optional; metadata team Postgres authoritative. Local manifests same schema.

### 7.1. Type and transformation grammar (normative initial contract)

Canonical types: Bool; Int(min,max); Decimal(precision,scale,min,max) represented scaled integer; Enum(set); String(max_len, charset / supported regex subset); Identifier(namespace,String), UnitValue(dimension,unit, exact numeric), Timestamp(profile explicit); Optional<T> (missing) distinct from Nullable<T> (null), Record(fields closed/open flag), Vector<T>(min_len,max_len, ordered), TaggedUnion(discriminator, cases supported subset). Constraints: equality/inequality, range, allowed set, length, required fields, uniqueness on bounded lists, explicit normalized semantic relation. For constraints unsupported parser retains OpaqueConstraint source location, cannot silently remove. Recursive schema ref graphs reject proof if no finite declared unroll; validate manifest boundary. Numeric domain overflow bounds derive from schema+semantics; Decimal e.g. 123.45 exact, no float. Source ranges inclusive; enum order canonical but list order preserved. Default insertion only explicit absent/default rule; null cannot treated absent silently.
DSL declarative module with version, source+target schema refs, mapping mode, domain restrictions, object constructors and typed expressions. Expressions: `field(path)`, typed literal, record, vector, map_enum exhaustive, if condition then otherwise, cast_exact, scale_ratio(numer,denom,rounding), concat/split only certified bounded patterns, presence test, coalesce with explicit null/missing choice, project/rename, bounded map/filter/fold with declare information loss and runtime semantics; invalid inputs typed ERROR, no arbitrary loops/recursion/regex beyond subset, no temporal randomness/current date or shell. Parser supports YAML front-end restricted schema (no unsafe tags/anchors over limits) or textual DSL; initially textual expression AST serialized JSON is canonical; generate human-readable YAML and deterministic IR. Source span tracked. 
Example MappingSpec (candidate not an accepted proof):
```yaml
apiVersion: contractlens.io/v1
source: erp-order-v1
target: accounting-order-v2
mode: preserve_selected
domain:
  amount: {decimalScale: 2, minMinor: 0, maxMinor: 100000000}
preserve: [order_id, currency, amount, status]
mapping:
  order_id: {op: field, path: order_id}
  currency: {op: field, path: currency}
  total_cents: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}
  status:
    op: map_enum
    value: {op: field, path: status}
    cases: {pending: active, reserved: active, shipped: completed, cancelled: cancelled}
lossPolicy: {allow: [], complement: disabled}
```
If status must preserve, collision witness pending and reserved with other fields equal. Schema validity of target active does not imply preserve status. Do not invent extra target fields; proposal might change target contract or add approved companion store. 
SchemaIR: kind/version, canonical fields/types/constraints, units, schema source paths, required/default/missing, ref graph and unsupported nodes. TransformIR: typed nodes DAG tree, op, inputs, output type/ref, domain guard, totality condition, span; deterministic canonical ordering/serialization. LossContract: mode (forward_preserve/bijective/retained_complement/explicit_loss), preserved projection/equivalence relation, approved loss fields/max tolerance, complement schema/rights/TTL and lifecycle, explicit prohibited losses, approved assumptions and domain, reviewer. 
Obligation: id/version, property kind, domain/formula hash, exact source/target+IR digests, encoding capability version, preserved fields, solver/profile bounds, source spans. Result: status PROVED scoped / COUNTEREXAMPLE validated / UNKNOWN / NOT_APPLICABLE / INVALID_DOMAIN; empirical tests separately TESTED_PASS/TESTED_FAIL/NOT_RUN; UNSUPPORTED_PROOF reason; solver outputs guarded and independent witness interpreter verification. Manifest proof entries aggregate status and each obligation result; stale on any input hash change.

## 8. Formal semantics, algorithms and proof scope

### 8.1. Domain and obligations
Let D(x) mean legal source input in declared domain; E(y) target validity; f typed partial forward transform, g inverse if supplied/generated; equivalence ~ approved explicitly, not inferred from field names. Input outside domain rejected via runtime guard (unless documented empirical checked profile separate); typecheck ensures memory-safe supported types. 
Mandatory proofs per mode (applicable obligations only):
- Domain satisfiability: exists x with D(x). Empty domain is INVALID_DOMAIN; solver timeout UNKNOWN. Not use vacuous unsat safety as pass.
- Total definedness: for all x∈D, f terminates/defined without unintended error within language semantics; verify violation query exists x D(x)∧¬defined(f,x), including missing access, divide by zero/overflow/enum uncovered. Resource-runtime failure is separate operational limit, not theorem.
- Target validity: all legal x map to output in E; violation exists x D(x)∧defined(f,x)∧¬E(f(x)).
- Preserved field/semantic relation: f respects approved invariant R(x,f(x)), e.g. order ID, amount in equivalent minor units/currency, cardinality, exactly selected info.
- Collision violation for required information: exists x1,x2 in D s.t. not equivalent on preserved projections and f(x1)=f(x2). If SAT and interpreter confirms, cannot recover required information solely from y. If all encoded domains covered and unsat, injective wrt equivalence in stated scope, not general full inverse proof.
- Forward/back laws for declared bijective modes: g(f(x))~x for all x∈D, and f(g(y))~y for all y in approved reachable target domain/provided E. Explicitly distinguish inverse over image f(D) from surjectivity on E; require separate domain check and appropriate obligations. 
- Stateful retained complement lens mode: get(s)=v, put(s,v') returns s' (or explicit error) with preserved residual state; PutGet get(put(s,v')) ~ v', GetPut put(s,get(s)) ~ s; optional PutPut only when declared/implemented and applicable; admissible update constraints and version binding. Complement derives from existing source state, tied to IDs/version, not fictitious reconstruction from target. If source/complement absent, report impossible/unknown, do not auto-retain prohibited PII. 
- Explicit loss mode: approved loss projections or tolerated differences must be within bounds, all prohibited losses still verified; no calling lossy transform reversible merely because approved. Use typed quotient equivalence if collapsing status intentionally and semantics reviewed; user chooses equality, not auto redefining to pass.
- Composition: f2∘f1 and back maps if legal, check f1(x) in intermediate declared D2, law/projection for combined pipeline and end-to-end target, first witnessed loss hop, not taking per-hop proofs to infer whole chain without assumptions.

### 8.2. Restricted sound SMT fragment
Encoding initially bounded integers, exact fixed scale decimals as scaled Int, bool/enum as finite tags, presence and null as explicit flags, record projections, finite branching, bounded vector indices/length/element tags, exact linear arithmetic/rational constant scale, definedness/domain and equality; use SMT-LIB and solver pinned. No non-linear unknown/unbounded arbitrary loops/externals/dynamic regex/timezone math automatically treated supported. Conditional transform encode guard and both branches; totality path respects guard to avoid false divide by zero in unreachable branch. Explicit checked arithmetic matching runtime overflow/rounding; if overflow semantics cannot encode faithful -> unsupported. Strings initially bounded length finite charset with exact supported operations/certified regex subset; some string theory functions unmodeled explicit UNKNOWN. Finite arrays unrolled bounded for declared max, prove range and uniqueness pairs when bounded; dynamic/unbounded lists empirical only. If proof profile narrows a broader source schema, adapter must enforce narrowed domain at runtime or explicitly advertise proof only for subset, not label general contract proven. SAT returns candidate witness, decode and independently evaluate domain + actual IR property violation. If mismatch encoding/interpreter -> UNKNOWN and compiler bug P0; preserve evidence. UNSAT conveys PROVED only if obligation coverage, exact encoding support, domain satisfiable and no solver unknown; record SMT input+result/version and assumptions; proof is relative to a trusted solver and encoder, not proof certificate check or universal theorem of business system. Compare bounded small exhaustive evaluator to solver queries, test encoding soundness for every supported op. 
Timeout/memory/unknown/non-sat invalid outputs -> UNKNOWN. Solver malformed result doesn't become SAT/UNSAT. Unmodeled business field not proofable; needs semantic approval. Property tests augmented with branch/counterexample-guided seeds for unsupported runtime fragment; label tested only, not proof. 
```
validate_schema_and_domain()
ir = normalize(typecheck(parse(mapping)), source, target, approved_loss_contract)
for obligation in construct_applicable_obligations(ir):
  if !supports_exact_encoding(obligation) or !domain_confirmed_nonempty:
     mark_unknown_or_invalid(...)
     run_approved_empirical_tests_if_possible()
     continue
  violation_formula = encode_negation_of_property(obligation)
  result = isolated_solver(violation_formula, time_memory_budget)
  if result == SAT:
     witness = decode_model(result)
     if interpreter_validates_actual_violation(witness, obligation):
        save_witness(minimize_under_budget(witness))
     else: fail_encoding_consistency_and_mark_unknown()
  elif result == UNSAT: record_scoped_proof_and_hashes()
  else: record_unknown()
compile_only_if_type_valid_and_policy_approved()
```

### 8.3. Compiler and code generation
Parse schema into canonical IR with source spans and diagnostics (no executable $ref includes). Resolve local/approved refs with allowlist digest/limits, cycle detection. AI mapping: redacted schemas types/field meaning/approved examples and optional docs source refs; deterministic exact and type-compatible candidates first, AI ranks/proposes DSL AST and questions. Human approves semantics/allowed loss. Typecheck every transform with explicit conversion/default/coverage; source references path must exist; unassigned required output error (unless approved default). IR normalization deduplicates constants/order where semantics preserve; deterministic optimize only proven-safe operations; no evaluation order affecting numeric error, missing/null or position. Codegen interpreter is reference; WASM compile pure module for supported subset with deterministic ABI (UTF-8 canonical JSON bytes or defined typed canonical intermediate; use fixed error codes, memory-managed ABI, input validation). No required WASI imports; runtime embedding sets fuel/epoch/time/memory and sandbox limits. Generated Python/TS wrappers call verified Rust native lib/binary or WASM runtime per profile; do not emit divergent arithmetic in different languages; typed validation + adapter request builder pure, actual API network IO not integrated in generated artifact by default. Differential test same valid/invalid inputs and semantic result or typed error, including overflow/null/order and UTF-8. Supply artifacts digest/version; schema drift recompile and verify; proof status not preserved blindly on backend optimization, backend equivalence tests required (no universal compiler correctness proof claim). 
Counterexample reduction uses deterministic shrinking of legal record fields/lengths/values while maintaining exact violated property/domain; time budget best-found, not globally minimal. Show two original inputs for collision, expected vs roundtrip, actual values, path/field spans, proof scope and severity. Suggest repair: approved rename/scale, explicit missing policy, enum widening (requires target schema owner), loss declaration or access-controlled complement, reject unsupported or restrict domain with runtime guard. Model can suggest, but human reviews mapping/target contract; rerun typecheck/obligations/tests. No silent contract relaxation.
 
### 8.4. Complement storage & privacy
Complement is explicit approved residual snapshot or per-entity durable value bound to logical source/target instance ID, mapping revision, timestamp/version and integrity hash. No global hidden state. If mode uses complement, generated wrapper accepts caller-provided scoped store interface (test/local example encrypted store), writes only through caller application policy; default runtime pure functions return complement update plan, not mutate store. Missing/stale complement -> typed error, cannot invent. Concurrent update precondition/version CAS tested; replay and TTL deletion means future inverse unavailable, report risk. Residual classification includes fields omitted from target, may contain confidential data; deny by default unless authorized, retention restrict, no raw export, no provider access. Prefer fully reversible mappings or approved allowed loss where complement not permissible. 
### 8.5. Drift and multi-hop
Schema drift compute semantic diff (required/enum/range/unit/narrow/cardinality/deprecated/ref), annotate impacted IR nodes via dependency graph, mark obligations/artifacts stale when affected source digest or semantic annotation changes. No auto reapproval for "minor" when semantic field changes; compare versions and mapping; generate new obligations/incidence counterexamples then reviewer accepts. Compose maps only when output domain satisfies next input, intermediate identity/loss projections explicit, typed IR source spans per hop; bounded solver on combined map or split verified conditions; if unproved compatibility or complement state across systems unknown, no end-to-end proof. Drift CI gate classifies exact schema parse/unsupported, changed required constraints, counterexamples, stale proof, current verified scope, tests; baseline no schema changes may reuse immutable requested proof only if every relevant digest and policy unchanged (compiler/solver/schema semantic version).

## 9. Public API, CLI, SDK, MCP

REST /v1 (common §17 auth/idempotency):
- POST/GET /projects; /projects/{id}/schemas ; GET /schemas/{id}/revisions ; POST /schemas/{id}/validate; GET /schema-revisions/{id}/diagnostics
- POST /projects/{id}/mappings; GET /mappings/{id}/revisions; POST /mappings/{id}/suggestions, /validate, /approve ; /mappings/{id}/versions freeze immutable revision
- POST /mapping-versions/{id}/verification-jobs; GET /verification-jobs/{id}, /events SSE, /obligations, /witnesses; POST /verification-jobs/{id}/cancel
- POST /mapping-versions/{id}/compile; GET /compilation-jobs/{id}, /diagnostics, /artifacts; POST /mapping-versions/{id}/test (synthetic fixtures/profile only)
- POST /projects/{id}/compositions (ordered mapping revision refs), /drift-checks; GET /drift-checks/{id}/results, /compositions/{id}/obligations
- POST /mapping-versions/{id}/bundle; GET /bundles/{id}, /manifest,/download; POST /bundles/{id}/verify (offline/local profile)
- GET /capabilities, /toolchains, /worker-pools (operator), signed webhook receiver. No endpoint to submit arbitrary external API writes.
CLI: `contractlens init`, `doctor`, `schema inspect --file schema.json`, `mapping suggest --source A --target B` (model opt-in), `check mapping.yaml`, `verify mapping.yaml --domain proof-profile.yaml`, `counterexample result-id`, `compile mapping.yaml --target wasm`, `generate --target python`, `test mapping.yaml`, `compose chain.yaml`, `drift old.json new.json`, `bundle export result-id`, `bundle verify bundle.zip`, `gate result-id`. Explicit proof and empirical status, exit 3 validated violation under gating, 4 unsupported/unknown/unapproved, 2 invalid/policy, 5 infra. 
MCP tools inspect_schema, suggest_mapping, validate_mapping, generate_obligations, verify_mapping, get_counterexamples, get_proof_scope, compile_adapter, check_drift, compose_contracts, export_contract_bundle, cancel_job. Typed inputs, approval for compile when policy demands; no actual HTTP call on external app or write to user repo; tool result ref/digest. Resources contractlens://project/{id}/mapping/{rev}/summary and evidence (honest unknown). MCP text fallback mandatory; UI views optional read-only. Python & TS SDK outputs logical versions, typed errors and proof states; CLI and CI same semantics. CI GitHub/GitLab webhook read-only artifact output, fail gate on confirmed violated mandatory property and stale/unknown required proof under strict policy, never auto changes thresholds. Remote PR/publish requires authorization.

## 10. Contract Bundle distribution and repository

Bundle manifest schema v1: product/compiler/solver/runtime versions, source and target schema digests, immutable mapping spec+IR, approved semantics/loss/domain, obligation catalog and scoped statuses/SMT inputs/hashes, validated witness/test suite and results, WASM/interpreter backend checks, generated adapter artifacts/digests, policy refs (no secrets), source licenses, signature/checksum, README replay. No raw customer examples/complements exported by default; use synthetic witness generated by constraints. If evidence protected, reference requiring authorization and inspect only if insufficient material. Verify format/hash/path/schema/size before parsing, no bundled untrusted scripts. Offline replay uses pinned local compiler+solver and artifacts, model not required. Verification result not transferable to different domain/schema/IR/solver encoding; provenance binds before/after. 
```text
contractlens/
  crates/{schema-ir,schema-import,parser,ast,types,ir,interpreter,obligations,smt-encoder,witness,compiler-wasm,composition,drift,bundle,cli,api,worker}
  adapters/{jsonschema,openapi,graphql,sql-ddl,odata,csv}
  verifier/{solver-supervisor,encoding-conformance}
  ai/{provider,semantic-mapping,repair-suggestions,schemas}
  runtimes/{native,wasm}; sdk/{python,typescript}; codegen/{templates,examples}
  apps/web; integrations/{mcp,github,gitlab}
  schemas/{schema-ir,mapping,loss,obligation,result,bundle}
  examples/{status-collision,decimal-units,serial-cardinality,null-missing,odata-mock,multi-hop}
  benchmarks/; tests/{unit,property,conformance,differential,security,e2e}; docs/{specifications,adr,guides,proof-scope,bench}; specs/; .specify/; AGENTS.md
  deploy/{compose,helm}; .github/; justfile; Cargo.lock; uv.lock; pnpm-lock.yaml
```
Do not build empty crates; logical packages may be merged by ADR but boundaries contracts remain. Rust CLI binary platform first, optional solver shipped/provisioned licensed dependency exact version, Wasm runtime artifacts + SDK wrapper packages, OCI control/solver/AI images. Local CLI offline works without service; local web Compose uses metadata. Helm team solver pools with networkless isolated runtimes and quotas; Mac/Windows compatible compiler/CLI and local solver smoke separately certified; no universal unsupported CPU guarantee. Test generated wrapper installation at clean machine under profile and no model.

## 11. Security-specific controls and failure modes

| Threat/failure | Mitigation |
|---|---|
| External $ref SSRF or data leak | parse offline default; explicit authorized digest refs via bounded fetcher, no arbitrary URL from model |
| Schema bomb recursive/huge | size/node/depth/fuel/time limits, cycle detection; no infinite unroll |
| YAML/object parser injection | safe data parser, no arbitrary tags/pickle/eval, source location and typed errors |
| Solver DoS or malformed output | isolated process, CPU/RAM/time, output size, timeout/unknown; no low-integrity proof |
| Encoder/interpreter semantic inconsistency | exhaustive small finite-domain + property + independent witness cross-check; any inconsistency P0 |
| Float rounding or overflow | exact scaled numeric semantics, explicit rounding/domain, checked operations; unsupported proof |
| Vacuous proofs empty domain | separate domain satisfiability, invalidate empty/unknown certification |
| Schema unsupported but ignored | retain unsupported constraint and scope, no silent assumption/narrowing without guard |
| Codegen includes side effect/network | pure IR and restricted WASM, no host capabilities; no code injection from field naming |
| Hidden lossy conversion | required loss policy and preserved projection, collision check, approved equivalence, witness |
| Complement leaks sensitive fields | deny by default, scoped caller store, expiry/version/ACL, no cloud/raw export |
| Old proof reused after drift | hash all semantics/versions, stale proof invalidates gate |
| AI hallucinates field/casts/evidence | typed check and source paths, review required, no AI verdict |
| Unsafe plugin claims proof | pinned conformance, unsupported op UNKNOWN unless audited exact encoder and runtime parity |
| Bundle tamper or arbitrary script | schema/digest/path/size/signature, inspect before execute safe interpreter/WASM |
| Cross-project artifact access | scoped API, dedicated worker and credential boundary, redaction and audit |

Observability: counts/sizes/types unsupported, parse/type errors, obligation statuses/solver durations, memory/timeouts, witnesses validated vs invalid, proof cache stale, compile target and artifact bytes, test parity, provider call consent/budget, job state and queues, no schema secrets/sample values in metrics/traces. Audit semantic approvals, complement policy, export and CI gate.
 
## 12. Testing and benchmark

Unit grammar/type inference/spans and semantics with valid/invalid syntax, shape constraints, null/missing, integer/decimal exact operations, guarded totality, string edge and bounded arrays. Property tests decode/encode canonical data equality, deterministic IR, interpreter and expected transformation, solver small exhaustive validation for all supported ops and combinations, SAT witness check, independently test UNSAT over finite small example universe. Differential interpreter/WASM/wrappers across random bounded data, errors, schema versions; compiler regression and drift, unsupported proof tests; reserved privileges and parser DOS/security; full UI/API/MCP/SDK installation. No raw confidential examples. 
| ID | Test and exact acceptance |
|---|---|
| CL-T-01 | project isolation and revoke schema/obligation/download access (FR01) |
| CL-T-02 | remote $ref denied by default, allowed local hash refs deterministic (FR02) |
| CL-T-03 | OpenAPI/JSON Schema import required/nullable/enums and unknown keywords retained (FR03) |
| CL-T-04 | GraphQL SDL nested list/nullability, recursive unsupported flagged (FR04) |
| CL-T-05 | DDL import numeric constraints without executing malicious SQL (FR05) |
| CL-T-06 | OData/CSV fixture typed schema; unknown format/culture explicit (FR06) |
| CL-T-07 | canonical types preserve identifiers/null vs absent, exact decimal, constraints (FR07) |
| CL-T-08 | AI wrong units/source path not auto-approved, reviewer annotations versioned (FR08/09/34) |
| CL-T-09 | immutable mapping revision and loss policy approval; changing mode stale (FR10/18) |
| CL-T-10 | malformed/huge DSL, arbitrary shell/network rejected with span (FR11) |
| CL-T-11 | non-exhaustive enum, required missing output, implicit unsafe narrowing fail or explicit unknown (FR12) |
| CL-T-12 | same spec→same IR and reference interpreter values/errors (FR13) |
| CL-T-13 | exact minor units and rounding edge, overflow bounds, currency annotation (FR14) |
| CL-T-14 | multi-serial to single loses cardinality; legal witness with 2 values (FR15/22) |
| CL-T-15 | bijective rename+enum/exact scale proves scoped inverse laws and executable samples (FR16/21) |
| CL-T-16 | pending/reserved→active actual collision; no fake inverse (FR16/22) |
| CL-T-17 | complement mode GetPut/PutGet verified within domain, missing/stale/complement deny (FR17) |
| CL-T-18 | approved quotient equality vs prohibited loss, not silently weakening comparison (FR18) |
| CL-T-19 | small finite-domain exhaustive comparison vs SMT encoder all supported ops and guards (FR19) |
| CL-T-20 | empty/contradictory domain never vacuously accepted; unsupported theory UNKNOWN (FR20/21/23) |
| CL-T-21 | SAT witness decode validated by interpreter; invalid model fails consistency and unknown (FR22) |
| CL-T-22 | timeout/unknown not PROVED; property test results separate (FR21/23) |
| CL-T-23 | minimized valid witness becomes executable regression fixture with version (FR24) |
| CL-T-24 | multi-hop incompatibility composition detects loss in chain and highlights hop (FR25) |
| CL-T-25 | source/target drift changes enum/scale, invalidates relevant proofs and artifacts (FR26) |
| CL-T-26 | proposed mapping repair requires domain reviewer and rerun, no auto weaker rule (FR27) |
| CL-T-27 | interpreter vs WASM exact parity and restricted guest network/memory/fuel (FR28) |
| CL-T-28 | generated TS/Python wrappers parity+typed error, no live API calls (FR29) |
| CL-T-29 | signed sanitized bundle import safe, tamper denied, offline verify without LLM (FR30) |
| CL-T-30 | REST/CLI/SDK/MCP same auth/jobs/results, no production mutation; UI keyboard (FR31–33) |
| CL-T-31 | provider opt-in policy, unapproved plugin op UNKNOWN and malicious install deny (FR34/35) |
| CL-T-32 | CI signed/scoped webhook dedup, unsafe/stale/unknown gate, no automatic publication (FR36) |
| CL-T-33 | PII/complement deny, cross-project access, solver cancellation/worker restore/quotas, retention (FR37/38) |
| CL-T-34 | independent clean install, all certified profiles, release signatures, proof docs and demo (FR39) |

### ContractLensBench
At least 100 curated mapping cases: 30 valid reversible/preserved, 35 definite information-loss/target validity/totality counterexamples, 15 lens complement and controlled approved-loss examples (including invalid complement), 10 schema drift/multi-hop, 10 unsupported/empty/timeout/ambiguous; disjoint primary label; locked holdout ≥30 stratified, each required importer/runtime/DSL feature positive/negative cases. Synthetic and licensed public schemas only, exact expected predicates and domain. Separate smaller exhaustive finite universe verify all possible values of limited types; solver encoder conformance against interpreter independent exhaustive reference. Negative test includes misleading examples/small domain inference; no false PROVED acceptable on suite, 100% counterexample validation. Eligible restricted holdout decision (scoped proof or validated counterexample) target ≥90% resolved within budgets; UNKNOWN coverage separately, not exclude difficult cases retrospectively. Roundtrip adapter parity 100% curated plus generated valid and invalid payloads; membership equality semantic not bytewise JSON ordering. Compare (a) field rename + JSON Schema validation; (b) property tests only; (c) typed SMT verifier; (d) AI suggestions off/on, same budgets and schemas; report novel counterexample count, steps to reviewed correct mapping, acceptance and cost/time/solver resources, no promise AI improves. Human pilot 3 independent synthetic integration cases, time to validated mapping, reviewer count. 
Bench performance small 1000 nodes, 20 fields x1KiB payload, bounded arrays and reference CPU; native vs WASM vs generated wrappers separate, runtime pure transformation not HTTP latency. Publish hardware, pin tool versions, timeout, exact corpus/holdout, false proofs, unsupported ops; update benchmark with version only not silently remove failed example. Release if all mandatory proof and runtime conformance requirements pass, regardless of attractive average score.

## 13. Deployment and reference demos

CLI single machine and pinned solver profile setup, `doctor` validates version/architecture, solver limits, runtime, compiler lock, no network required for offline cached examples. 
Demo A: supply two synthetic schema files, candidate status mapping, verify -> collision witness; reviewer accepts explicit category-equivalence or changes target; rerun proof and generate WASM + Python adapter, run offline. Demo B: exact Decimal to minor units with input bounds vs extra precision, nullable/missing shape examples; legal counterexample and explicit loss policy. Demo C: multi-hop integration changed enum and drift gate fails with new witness. Demo D: two-direction retained-complement fixture with approved non-sensitive values, GetPut/PutGet and stale complement failure. Demo E: source OData mock + HTTP target payload (pure request builder and sandbox service), schema validation and IR tests, no real external calls. 
Team profile: Compose/Helm, Rust API+PG/CAS, networkless bounded solver worker pool, optional Python local model worker with policy, OIDC/TLS, isolated runtime workers, storage caps and retention, alert on solver/queue/timeouts/stale artifacts and worker leaks. Backups metadata proof manifest refs, encrypted secrets storage per deployment, restore and offline reverify. API/CLI/SDK versioning and ABI frozen at stable release; artifact compatibility matrix and exact solver/encoder version, upgrade invalidates proof only if semantics impacted. Public docs: grammar semantic reference, examples, supported proof fragment/unsupported cases, precise proof scope/loss policies, artifact ABI/wrapper use, security restrictions, connector/plugin guide, MCP config and tool approval, benchmark reproduction, support policy. No real data in examples. 

## 14. Risks, sources and implementation decisions

| Risk | Mitigation and decision |
|---|---|
| Prior research tooling already covers lenses | benchmark practical cross-API workflows and loss counterexamples; not new mathematical theory |
| Expressive DSL makes verification undecidable/general | deliberately finite restricted certified fragment, UNKNOWN on unsupported complexity, empirical separate |
| Encoder bug yields false proof | independent interpreter validated witnesses, exhaustive finite-domain checks, negative controls, versioned semantics; P0 |
| User changes business equality just to pass | reviewer and loss policy explicit, stable IDs and RFC, no silent narrowing |
| Runtime semantics differs in wrappers/WASM | shared IR/reference interpreter and exact numeric/error parity tests, compiled target unsupported if fails |
| Complement introduces persistent PII | deny default, explicit store contract, version/expiry/ACL and no real automatic writes |
| Source schema incomplete meaning | user-reviewed units, identity/cardinality, AI questions, no proof unknown semantics |
| Solver cost/resource exhaustion | bounded jobs, time/memory caps, portfolio focus restricted DSL, report unknown |
| OpenAPI/GraphQL/OData dialect inconsistency | supported subset and format versions, retain unsupported constraints, contract conformance fixtures |
| Scope too big solo | pure interpreter core before SMT/backend/UX, extend only via tested semantics; final scope still mandatory |
 
Official and research references: Z3 Guide https://microsoft.github.io/z3guide/ ; Wasmtime security/runtime limits https://docs.wasmtime.dev/ ; JSON Schema https://json-schema.org/ ; OpenAPI specification https://spec.openapis.org/oas/latest.html ; GraphQL https://spec.graphql.org/ ; OData https://www.odata.org/documentation/ ; Rust https://doc.rust-lang.org/ ; MCP https://modelcontextprotocol.io/ ; bidirectional lens synthesis https://arxiv.org/abs/1710.03248 and https://github.com/amiltner/LensSynth ; existing mappings §1. Exact supported proof fragment and solver toolchain chosen/tested stage 0, not claim all current spec features. Default local offline, no complement, explicit equality, no AI unless chosen, GPL/copyleft dependency/source review before packaging. Need owner approval for privacy/real data, paid cloud, publication/name/license, semantic proof-domain reduction/mandatory scope change. D0 name/helpers/implementation details delegated to developer through SDD, D1 language/tool choices ADR with conformance.

## 15. Roadmap 0 → full stable GA

Mandatory stages, not aspirational backlog. Every stage feature spec/plan/tasks/checklist/negative tests and measured acceptance, no stage closes on docs alone. Exact task-level file and function names after respective SDD gate, prior to code.

| Stage | Dependencies | Deliverables | Exit gate |
|---|---|---|---|
| 0 Research and formal scope | none | competitive research, 3 integration examples and invalid mapping witnesses, finite domain semantic definition, compiler/solver/WASM feasibility spikes, version pins, threat model, Constitution | status collision + exact bijection recognized by model; approved scope/proof meaning and licensed samples |
| 1 Repo / CI / SDD | 0 | Rust workspace, TS/Python tools, lockfiles, tests justfile, spec guard, interface docs, CI and license proposals | clean build, fixture schema rejects unknown, SD initial |
| 2 Project + artifacts | 1 | metadata, auth, CAS, schema version/project/approval state, quotas and local CLI config | IDOR tests, immutable hashes, replay paths safe (FR01/02, T01/02) |
| 3 Schema importer core | 2 | JSON Schema/OpenAPI subset, ref graph, diagnostics, schema IR | unknown retained and remote refs denied; fixtures positive/negative (FR03, T03) |
| 4 Additional importers | 3 | GraphQL, PostgreSQL/MySQL DDL, OData v3/v4 metadata, CSV typed profiles | conformance fixtures each and unsupported constructs clear (FR04–06, T04–06) |
| 5 Canonical types and annotations | 3/4 | exact Decimal/int/missing/null/unit/enum/records/vectors and domain guards, semantic review rules | property tests and cardinality/rounding edge, no implicit unit/ID conversions (FR07/08, T07/08) |
| 6 DSL parser and mapping registry | 5 | grammar YAML/text front-end canonical AST, spans, safe parse, versioned modes/loss contract and approval | malformed DSL rejected and immutable revision (FR10/11/18, T09/10/18) |
| 7 Typechecker and interpreter | 6 | definedness, typed IR, exact numeric, enum/list/default/cardinality, pure evaluator | reference runtime deterministic, invalid branch/overflow errors (FR12–15, T11–14) |
| 8 Inverse/lens core | 7 | inverse supported constructors, explicit equivalence and collision, retained complement/put-get contracts | rename/enum and status collision examples, stale complement fails (FR16–18, T15–18) |
| 9 Obligation generator and SMT encoding | 7/8 | finite supported fragment encoding, theory capability markers, solver supervision/domain satisfiability, timeout | exhaustive small model parity for ops; empty domain invalid, unknown explicit (FR19/20, T19/20) |
| 10 Verification and witnesses | 9 | obligations evaluation/statuses, model decode/runtime validation, minimization, proof metadata and negative controls | SAT witness independently real, UNSAT scope exact, timeout unknown (FR21/22, T21/22) |
| 11 Property test fallback and generation | 7/10 | synthetic edge generator, branch coverage, witness regression fixtures, empirical status | unsupported tested-only not proved, valid minimized witnesses (FR23/24, T22/23) |
| 12 WASM backend | 7/10/11 | pure certified backend, ABI, fuel/memory, codegen differential conformance | runtime parity every curated case, restricted imports and fail typed unsupported (FR28, T27) |
| 13 Adapter SDK export | 12 | Python/TS wrapper generation and native runtime binding, fixture request builder, safe bundle draft | typed adapters deterministic parity, offline and no external calls (FR29, T28) |
| 14 Composition and drift | 10/11/13 | compose compatible IR, end-to-end obligations, schema-diff impact, stale proof and cache | multi-hop counterexamples, changed enum/scale invalidates proof (FR25/26, T24/25) |
| 15 AI suggestions and repair | 5/7/10/14 | local/provider adapter, source evidence, typed proposals and questions, review flow | model off works, hallucinated fields blocked, no contract weakening (FR09/27/34, T08/26/31) |
| 16 Bundles and verification portability | 10–15 | signed versioned artifacts, proof scope/manifests, privacy, offline verification import | exact signed independent replay/no provider, tamper denied (FR30/37, T29/33) |
| 17 Public surfaces | 16 | REST/CLI/SDK job handles, MCP tools/resources text fallback, scoped approval, CI gate APIs | CLI/MCP/API consistent and unauthorized blocked (FR31/33, T30) |
| 18 Web and CI/plugins | 17/14/15 | schema/mapping editor, obligation/witness/diff graph, accessibility, signed GitHub/GitLab CI, plugin conformance | end-to-end sample and CI unknown/stale gate, unsafe plugin denied (FR32/35/36, T30–32) |
| 19 Team and ops | 2/12/16–18 | persistent team/Helm, isolated solver/runtime quotas, OIDC, backup/recovery, retention and telemetry | solver interruption, recovery, cross-project negative and documented profile (FR37/38, T33) |
| 20 Full benchmark + certification | 0–19 | 100 scenarios, locked proof/differential evaluations, performance, compatibility and independent pilots, docs | all CL-FR/NFR/T and security gates pass, actual benchmark public, no P0/P1 |
| 21 Stable GA | 20 | freeze DSL/IR/API/ABI/bundle, signed binary/WASM/wrappers/OCI/Helm, clean machine install, migration and support | final §18+SD, maintainer approval; independent proof/compile/replay (FR39, T34) |

Trace coverage CL-NFR: 1/2 parser limits stages 3/6/9, 3–6 formal bounds and proof at 8–10, performance at 7/12/20, runtime parity 11–13, privacy/ops at 16/19, surfaces 17/18, final all stage 20. Preliminary effort ~34–58 full-time person-weeks for one experienced engineer; formal encoding/backend conformance may expand estimate; stage 0 and 9/12/16 recalculate. Not a commitment. Highest risk encoding soundness, prioritize exact restricted DSL and evidence over breadth; do not drop final mandatory scope without RFC. 

---

## 16. Engineering standards, Spec-Driven Development и управление изменениями

### 16.1. Source of truth

Этот документ — Master Product Specification для полного GA. Утверждается владельцем на этапе 0, переносится в `docs/specifications/technical-specification.md` с git revision и checksum. Название и номер редакции документа не являются версией приложения. Все FR/NFR, тестовые группы и этапы, перечисленные как обязательные, относятся к первому стабильному релизу. Alpha, beta и internal RC — промежуточные вехи, а не основания закрыть ТЗ. Новую необязательную функциональность добавлять через RFC только при доказанной ценности; не переносить обязательные требования в backlog без явного изменения Master.

SDD обязателен от первого коммита до GA и для поддержки. Основной dev workflow — GitHub Spec Kit (pin совместимую версию на этапе 0; не runtime dependency). При несовместимости клиента допустимы локальные templates/scripts, сохраняющие тот же процесс. Официальный ориентир: https://github.github.io/spec-kit/quickstart.html и https://github.com/github/spec-kit. Выбирается living-spec модель: спецификация не архивируется после coding, а развивается в git вместе с контрактами.

### 16.2. Project constitution

- Источник ожидаемого поведения — утверждённые contracts и invariants, не текст LLM и не случайно сложившийся код. Неизвестное отмечать UNKNOWN / BLOCKED.
- AI предлагает структурированные решения с provenance; deterministic executor, solver или человек по политике определяет допустимость. Никакого обхода approvals.
- Contract-first: REST/CLI/MCP, схемы, события, plugins, migration compatibility. Генерация SDK из versioned API, не ручное дублирование.
- Test-first для алгоритмов, проверок безопасности, state machines, data integrity и bugfix: Red → Green → Refactor. Для throwaway spikes допустимо исключение с пометкой, не переносить spike в production без review.
- Reproducibility: immutable source, input/seed/version/digest, test environment profile, offline replay where certified. Измеренные результаты отдельно от прогнозов.
- Privacy and security: наименьшие права; secrets не в prompts, telemetry, artifact, source или test fixture. Изоляция проекта, контроль egress, side effects и quotas по умолчанию.
- Не добавлять инфраструктуру ради списка технологий. ADR только при измеренной необходимости, фиксировать ограничения и trade-off.
- Open source: воспроизводимая установка, понятные контракты, sample data с лицензией, документация, отсутствие зависимости от чужого собственного pet project.
- Без fabricated approvals, подгонки thresholds, скрытых изменений scope, молчаливого игнорирования ошибок или выдачи гипотезы за подтверждённый факт.
- Maintainer отвечает за критерии accepted; инструменты CI и агенты не имитируют независимое human approval.

### 16.3. Lifecycle feature

| Шаг | Artifact | Gate |
|---|---|---|
| Constitution | project principles, Master revision | Утверждены scope/границы |
| Specify | `spec.md`, requirement IDs, user scenarios, non-goals | Каждое правило проверяемо, include error/deny/edge cases |
| Clarify | `decisions.md` | Разрешить блокирующие вопросы; default обратимых решений указан |
| Plan | `plan.md`, state model, API/contracts, ADR, threat model | Проектные интерфейсы/версии и отказоустойчивость согласованы |
| Checklist | review checklists | Согласованность, приватность, полнота, измеримость |
| Tasks | `tasks.md`, deps and test IDs | Каждый task имеет результат и проверку, порядок выполнения |
| Analyze | independent consistency check | Нет orphan IDs, конфликтов, неразрешённых критических допущений |
| Implement | tests, source, docs | Red/Green/Refactor; не менять требования задним числом |
| Converge | acceptance evidence, review report | Все gaps превращаются в задачи, а не удаляются из spec |
| Merge | protected PR, CI, trace links | Успешные tests/security checks, approved changes, актуальная документация |

Для каждой крупной части сделать feature folder `specs/NNN-short-name/` со spec/plan/tasks, contracts, checklists, decisions, test-plan, acceptance. В `docs/specifications/requirements.yaml` — stable IDs и source sections; `traceability.yaml` — ID→feature→task→test→PR→release evidence. Runtime evidence хранится в защищённом CAS/CI с checksums и expiry, в git только безопасные ссылки. Статусы planned, specified, ready, implemented, verified, accepted, blocked; состояние accepted требует фактического результата и подтверждения. Изменение spec делает зависимое evidence stale до rerun.

### 16.4. SDD / CI

- `.specify/memory/constitution.md`, `AGENTS.md` (инструкции агентам), `docs/adr/`, `docs/rfcs/`, `specs/`, `scripts/spec/`; `just spec-check`, `just spec-trace`, `just spec-contract-check`, `just spec-release-check`.
- Gate SD-01: Master revision и Constitution до production implementation; draft не считается approved.
- SD-02: 100% обязательных requirement IDs имеют feature и acceptance test/review criterion; no duplicates, no orphan IDs.
- SD-03: готовность feature до coding — spec/clarify/plan/checklist/tasks/analyze; исключение только явно маркированный research spike.
- SD-04: изменения public contracts соответствуют schemas; compatibility and regeneration tests.
- SD-05: failing/regression tests до исправления; проверены positive, negative, missing info, denial.
- SD-06: PR template содержит IDs/spec link/tasks/tests, security impact, contract diff, measured evidence; main protected.
- SD-07: CI check detects missing artifacts, invalid schema, unmapped requirement, stale evidence, unapproved changes; semantic review обязателен дополнительно.
- SD-08: независимый acceptance и review; no skipped failing tests for mandatory scope.
- SD-09: final traceability 100% accepted с фактическими artifacts; no unresolved critical/major gaps.
- SD-10: bug fixes связывать с исходным spec; change behavior requires RFC and test changes before implementation.
- SD-11: AI agent работает в разрешённом scope; не отправляет secret, не создаёт remote PR/release без полномочий.
- SD-12: аудит revision + approvals, возможность повторить CI по pinned checkout и tooling.

Разрешение решений: D0 локальные обратимые детали решает developer; D1 техническая архитектура — spike, benchmark, ADR и review; D2 право доступа, покупка/публикация, лицензия, облачная отправка конфиденциального материала, изменения безопасности, изменение обязательных scope/threshold — отдельное согласование владельца; D3 доказанный blocker — documented evidence и варианты. Независимые готовые задачи продолжаются. Не обещать полное отсутствие вопросов: реальные права, внешние аккаунты, vendor behavior и performance неизвестны до проверки. Не подменять их assumptions.

## 17. Общие эксплуатационные контракты, управление доступом и сопровождение

### 17.1. API и jobs

Все REST endpoints versioned (/v1), JSON schema + OpenAPI и problem+json errors. Общие fields: `request_id`, stable `code` (INVALID_INPUT, POLICY_DENIED, APPROVAL_REQUIRED, CONFLICT, RESOURCE_LIMIT, UNSUPPORTED, INCONCLUSIVE, INTERNAL_ERROR), human message, field errors, correlation ref. Human message не используется как verdict. List pagination cursor opaque, sort deterministic, filter by project. 404 по неизвестному/неразрешённому object as policy; authZ проверяется на каждой сущности/download/SSE. POST создания jobs принимает idempotency key (scope + hash input), одинаковый запрос возвращает logical job, иной body с тем же key — 409. Job state durable and separate from verdict; cancellation и approval idempotent. SSE event id, reconnect cursor, ordered per job; events не доверяют raw payload. Large artifacts stored CAS, metadata DB stores reference, size, hash, classification, ACL. No direct browser object-store credentials. CLI machine-readable output, documented exit codes: 0 operation completed as expected (не значит universal safety), 2 policy/validation/block, 3 known failed condition / unsafe, 4 incomplete/inconclusive/unsupported, 5 infra error; cancellation separate documented signal/128+ convention. All configurable hard limits server-enforced.

### 17.2. MCP, SDK, plugins

MCP server uses official SDK, stdio local first, Streamable HTTP authenticated via tested supported flow; apply server-side project scopes to tools/resources, typed structured outputs, pagination/size cap, jobs return handle, tool errors explicit. No payment, production writes, deployments, account connection or secret exposure by model. Approval belongs to external authenticated reviewer, not a free-text agent instruction. Resource IDs opaque, no arbitrary path/URL. Tool descriptors explain read-only vs effectful lab job; enforce policy independent of hints. Optional embedded MCP Apps only read-only evidence views with text fallback; MCP base client compatibility tested. Python/TS SDK generated or validated from OpenAPI with async job polling and idempotency, no admin token in browser. Document tested host integrations with config examples; no universal claim.

Plugins pinned digest/version, SPDX license, declared capabilities, typed input/output contracts, compatibility preflight, contract suite for normal/denied/timeout/cancel/retry/mismatch/cleanup. Trusted admin installs explicitly; no issue/message-triggered downloads or arbitrary code execution. Untrusted logic runs in sandbox with declared rights and resource quotas. Update cannot silently change execution policy, evidence or supported contract. Publish plugin guide and one third-party-style reference plugin.

### 17.3. Security, storage and operation

Threat model includes untrusted inputs (repo, payload, schema, prompt injection, malformed files, plugin, artifact), guest→host escapes, IDOR, cross-tenant access, credential leakage, replay/double side effect, confused deputy, supply-chain and denial of service. Threat matrix: asset, attacker assumptions, entry, mitigation, verification ID, residual risk. Treat LLM output as untrusted typed data; separate policy/authorization from AI. Parse with limits, sanitize paths, verify digests, reject symlink/traversal, zip bombs, and untrusted commands. Use read-only approved imports and synthetic fixtures; any real sample ingestion is separately approved, minimized, classified, redacted before provider egress, raw restricted buffer expires. No production mutation in supported GA workflow. Local personal mode defaults to loopback; team OIDC plus TLS and scoped service principals. Server-side project membership Owner/Admin/Reviewer/Developer/Operator/Service scoped; operator not automatic data reader. Signed webhook validation and replay protection; OAuth scopes minimal; unavailable external accounts block live certification (contract tests alone not claim live).
 
Execution profiles: trust-level and network policy explicit. Rootless Docker trusted local own material; team workers isolated dedicated Linux machines/sandbox or appropriate hardened runtime, no Docker socket, host mounts/namespaces, arbitrary privileged or direct control-plane creds in guests. Kubernetes namespace alone not security boundary. Build/download from allowed registry through reviewed route separate from experiment; offline with pinned cached inputs as supported. Job CPU, RAM, time, concurrency, model tokens, bytes and storage budgets; cancellation, retries only for idempotent logical operation. Leases and ownership persisted, cleanup and orphan reaper drills. Outbox for state and events, at-least-once delivery with dedup; no claim global exactly-once. 

Retention per project: defaults 30d sanitized evidence, 7d raw quarantined materials if allowed, audit metadata 90d, configurable retention respecting obligations. Delete/revoke applies filesystem/CAS refs, DB, derived artifacts, indexes, eventual backups by expiry. Legal hold with explicit authority and audit; no automatic irreversible wipe outside scope. OIDC/TLS, short-lived session/service credentials, encrypted storage according to deployment profile, rotate secrets, policy version; secrets in approved secret manager not environment dumps. Logs structured OTel trace and correlation ID, counters, durations, queue depth, cancellations, artifact bytes, cost/budgets and verdict rates; no raw sensitive payload or unbounded labels. Alert topics: backlog, lease expiry, data gap/coverage as appropriate, resource limits, provider failures, cleanup and backup. Operator runbook incident response, recovery, access revocation, secret rotate and restore check.

### 17.4. Reliability and deployment lifecycle

Local reference install via Compose without mandatory SaaS, `doctor` command checks versions, memory/disk, runtime, capabilities and permissions. Team profile with persistent PostgreSQL metadata and private S3-compatible CAS, separated API/worker roles; cluster profile where certified with Helm, network policy, secret references, dedicated sandbox worker nodes, scaling and pod disruptions, queues/load shed. PostgreSQL transactions protect metadata state; no distributed consistency assumed outside explicit contracts. CAS creates immutable content digest, reference lifecycle and retention GC with race-safe locks. Migration rehearsal with backups; forward-compatible metadata schema, tested older artifact/contract migrations, rollback or roll-forward plan. Graceful drain on update, no silent loss of outstanding approval/run state. Backup of metadata, configs and evidence according to project policy; optional PITR profile, documented reference RPO≤15 min / RTO≤2h targets verified via drill (not guarantee for arbitrary infra). 
CI: lint, type, unit/property, contract schemas, integration with pinned service images, E2E/negative and threat tests, deterministic replay, license/secret scan/dependency audit, SBOM, docs command smoke, release sign. Untrusted PR workflow never has publish secrets/privileged runner. Required CI checks; test isolation; controlled dedicated security runners. Release: Apache-2.0 proposed, owner approves before publication; SPDX notices, provenance/SBOM, signed OCI/container and downloadable artifacts, exact version compatibility + known limits, reproducible reference install from clean host, independent replay or verification without model. Bundle and container digests verified; don't execute arbitrary imported scripts; public README English, localizations and contributor guide; SECURITY.md, CODE_OF_CONDUCT, CONTRIBUTING, templates, changelog. Patch security fixes, backward-compatible minors, breaking majors with RFC/deprecation/migration; mandatory features not deferred to release after GA.

## 18. Финальная Definition of Done и проектная полнота

- [ ] Master / Constitution / final support matrix approved and all requirement IDs linked to accepted evidence; all original tests and SD gates pass.
- [ ] Все этапы roadmap завершены, no hidden mandatory TODO, no P0/P1. P0: unauthorized access/production change, leak, false safety/proof, corrupted evidence/data, privilege escalation. P1: mandatory supported workflow invalid, incorrect determinism, resource recovery failure, install/replay impossible on certified profile. P2 minor cosmetic/nonblocking documented with issue.
- [ ] Каждый claimed support profile has real positive and negative tests; unsupported modes honestly reported, live-provider compatibility separately marked; release docs exact versions and platform prerequisites.
- [ ] Actual measured benchmark + negative suites + security/ops drills and independent reproducibility demonstrate promised behavior; no fabricated accuracy, cost, stars or time saved.
- [ ] All user surfaces (CLI/API/SDK/MCP and web UI) available, consistent authorized behavior; works independently of other portfolio projects; example walkthrough in README runs from clean setup.
- [ ] Signed release artifacts/checksums, dependency licenses, synthetic/public sample permissions + no private user data, install/upgrade/rollback/migration docs, operator and contributor handbook, security policy are present.
- [ ] Human maintainer approves release and external publication; CI verifies trace; missing rights/hardware/benchmark evidence blocks affected certification.
- [ ] No automatic unapproved irreversible actions. Documented data limits, model limits and scope of proof vs empirical evidence. First 1.0 GA is final target; later patch/minor releases are maintenance or genuinely new optional scope.

Этот текст — полноценная конечная спецификация продукта, но не уже выполненная реализация и не попытка заранее предсказать неизвестные версии библиотек или реальные результаты benchmark. На каждом этапе SDD уточняет технический implementation plan, tests, file paths and exact pinned versions до coding. Если обнаружено противоречие, не переделывать цели молча: использовать предыдущие правила change control. Основные решения о технологии, scope, безусловных ограничениях, контрактах, acceptance и порядке разработки зафиксированы здесь.

## 19. Матрица трассировки обязательных требований (RTM)

Матрица фиксирует основной этап интеграции требования и обязательные тесты из §12; зависимые этапы из §15 также обязательны. Это план проверки, а не утверждение о выполненных тестах. На этапе 1 формируется машиночитаемая RTM (requirement → stage → implementation path → test ID → run artifact → acceptance status); gate RC сверяет её с этой таблицей. При дополнении покрытия новые test ID добавляются без удаления исходных требований. Все NFR должны иметь отдельный воспроизводимый test/benchmark artifact и фактическое измерение на этапе сертификации, а также профиль среды и актуальный статус.

| Requirement ID | Primary implementation stage | Required acceptance tests |
|---|---:|---|
| CL-FR-01 | 2 | CL-T-01 |
| CL-FR-02 | 2 | CL-T-02 |
| CL-FR-03 | 3 | CL-T-03 |
| CL-FR-04 | 4 | CL-T-04 |
| CL-FR-05 | 4 | CL-T-05 |
| CL-FR-06 | 4 | CL-T-06 |
| CL-FR-07 | 5 | CL-T-07 |
| CL-FR-08 | 5 | CL-T-08 |
| CL-FR-09 | 15 | CL-T-08 |
| CL-FR-10 | 6 | CL-T-09 |
| CL-FR-11 | 6 | CL-T-10 |
| CL-FR-12 | 7 | CL-T-11 |
| CL-FR-13 | 7 | CL-T-12 |
| CL-FR-14 | 7 | CL-T-13 |
| CL-FR-15 | 7 | CL-T-14 |
| CL-FR-16 | 8 | CL-T-15, CL-T-16 |
| CL-FR-17 | 8 | CL-T-17 |
| CL-FR-18 | 8 | CL-T-09, CL-T-18 |
| CL-FR-19 | 9 | CL-T-19 |
| CL-FR-20 | 9 | CL-T-20 |
| CL-FR-21 | 10 | CL-T-15, CL-T-20, CL-T-22 |
| CL-FR-22 | 10 | CL-T-14, CL-T-16, CL-T-21 |
| CL-FR-23 | 11 | CL-T-20, CL-T-22 |
| CL-FR-24 | 11 | CL-T-23 |
| CL-FR-25 | 14 | CL-T-24 |
| CL-FR-26 | 14 | CL-T-25 |
| CL-FR-27 | 15 | CL-T-26 |
| CL-FR-28 | 12 | CL-T-27 |
| CL-FR-29 | 13 | CL-T-28 |
| CL-FR-30 | 16 | CL-T-29 |
| CL-FR-31 | 17 | CL-T-30 |
| CL-FR-32 | 18 | CL-T-30 |
| CL-FR-33 | 17 | CL-T-30 |
| CL-FR-34 | 15 | CL-T-31 |
| CL-FR-35 | 18 | CL-T-31 |
| CL-FR-36 | 18 | CL-T-32 |
| CL-FR-37 | 19 | CL-T-33 |
| CL-FR-38 | 19 | CL-T-33 |
| CL-FR-39 | 21 | CL-T-34 |

Нефункциональные требования CL-NFR-01…22: отдельные stage-20 gates с ID каждого NFR, метрикой/ожидаемым результатом из §5 и тестовым artefact; release review stage-21 не допускает отсутствующих evidence.

Общие требования SD-01…SD-12 (§16) контролируются на каждом feature gate и итоговом RC. Все спецификации публичных протоколов также включаются в RTM (ссылка на контрактную схему и conformance suite).

