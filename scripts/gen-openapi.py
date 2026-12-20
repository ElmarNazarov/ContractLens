"""Regenerate schemas/openapi.json from the axum router in crates/server/src/api.rs.

Routes are registered in api.rs only; their handlers live in api.rs, the handler modules
api_*.rs, ai.rs, auth.rs (service principals), quota.rs (project quotas) and retention.rs
(retention, legal hold, deletion, maintenance). The unversioned operational endpoints (/health,
/ready, /metrics) are outside /v1 and are documented in docs/operations/ instead.

Request bodies are derived from the serde request structs the handlers parse (field names,
types, required fields and `deny_unknown_fields`); success status codes and media types from
the handler bodies; response schemas from the component table below, which mirrors the JSON
documents the handlers build. Problem codes come from crates/server/src/problem.rs.

    python scripts/gen-openapi.py          # rewrite schemas/openapi.json
    python scripts/gen-openapi.py --check  # exit 1 if the committed file is out of date
"""

import json
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
API = root / "crates/server/src/api.rs"
API_MODULES = sorted((root / "crates/server/src").glob("api_*.rs"))
AI = root / "crates/server/src/ai.rs"
AUTH = root / "crates/server/src/auth.rs"
QUOTA = root / "crates/server/src/quota.rs"
RETENTION = root / "crates/server/src/retention.rs"
# Later sources win on a name clash: the server's own request structs come last.
SOURCES = [
    root / "crates/core/src/schema.rs",
    root / "crates/verify/src/smt.rs",
    root / "crates/cli/src/engine.rs",
    AI,
    AUTH,
    QUOTA,
    RETENTION,
    *API_MODULES,
    API,
]
OUT = root / "schemas/openapi.json"


def camel(name: str) -> str:
    head, *rest = name.split("_")
    return head + "".join(w.title() for w in rest)


def parse_structs() -> dict:
    """serde structs by name: fields with type, json name, whether optional, description."""
    structs = {}
    pat = re.compile(r"((?:\s*(?:#\[[^\]]*\]|///[^\n]*)\n)+)\s*(?:pub )?struct (\w+) \{(.*?)\n\}", re.S)
    for path in SOURCES:
        src = path.read_text(encoding="utf-8")
        for m in pat.finditer(src):
            attrs, name, body = m.group(1), m.group(2), m.group(3)
            if "Deserialize" not in attrs:
                continue
            fields, pending, doc = [], [], []
            for line in body.splitlines():
                line = line.strip()
                if line.startswith("///"):
                    doc.append(line[3:].strip())
                elif line.startswith("#["):
                    pending.append(line)
                elif ":" in line and not line.startswith("//"):
                    fname, ftype = line.removeprefix("pub ").split(":", 1)
                    fields.append(
                        {
                            "name": camel(fname.strip()) if "camelCase" in attrs else fname.strip(),
                            "type": ftype.strip().rstrip(","),
                            "default": any("default" in a for a in pending),
                            "doc": " ".join(doc),
                        }
                    )
                    pending, doc = [], []
            structs[name] = {"fields": fields, "closed": "deny_unknown_fields" in attrs}
    return structs


def parse_unit_enums() -> dict:
    """serde unit-variant enums (`rename_all = "snake_case"` or as written) by name: JSON values."""
    enums = {}
    pat = re.compile(r"((?:\s*(?:#\[[^\]]*\]|///[^\n]*)\n)+)\s*pub enum (\w+) \{(.*?)\n\}", re.S)
    for path in SOURCES:
        for m in pat.finditer(path.read_text(encoding="utf-8")):
            attrs, name, body = m.group(1), m.group(2), m.group(3)
            if "Deserialize" not in attrs:
                continue
            variants = [
                v.strip().rstrip(",")
                for v in body.splitlines()
                if v.strip() and not v.strip().startswith(("#", "//"))
            ]
            if not all(re.fullmatch(r"[A-Z]\w*", v) for v in variants):
                continue  # data-carrying enums are not plain strings
            snake = 'rename_all = "snake_case"' in attrs
            enums[name] = [re.sub(r"(?<!^)(?=[A-Z])", "_", v).lower() if snake else v for v in variants]
    return enums


STRUCTS = parse_structs()
ENUMS = parse_unit_enums()
COMPONENTS: dict = {}


def type_schema(t: str) -> dict:
    t = t.replace(" ", "")
    if t.startswith("Option<"):
        return type_schema(t[7:-1])
    if t.startswith("Vec<"):
        return {"type": "array", "items": type_schema(t[4:-1])}
    if t.startswith("BTreeMap<String,"):
        return {"type": "object", "additionalProperties": type_schema(t[16:-1])}
    if t == "String":
        return {"type": "string"}
    if t == "bool":
        return {"type": "boolean"}
    if t in ("usize", "u64", "u32"):
        return {"type": "integer", "minimum": 0}
    if t.endswith("Value"):
        return {}
    name = t.split("::")[-1]
    if name in ENUMS and name not in STRUCTS:
        return {"type": "string", "enum": ENUMS[name]}
    if name in STRUCTS:
        COMPONENTS.setdefault(name, None)
        if COMPONENTS[name] is None:
            COMPONENTS[name] = struct_schema(name)
        return {"$ref": f"#/components/schemas/{name}"}
    raise SystemExit(f"gen-openapi: no schema for Rust type {t}")


def struct_schema(name: str) -> dict:
    s = STRUCTS[name]
    props, required = {}, []
    for f in s["fields"]:
        sch = type_schema(f["type"])
        if f["doc"]:
            sch = {**sch, "description": f["doc"]} if "$ref" not in sch else {"allOf": [sch], "description": f["doc"]}
        if f["type"].startswith("Option<"):
            sch = {"anyOf": [sch, {"type": "null"}]}
        props[f["name"]] = sch
        if not f["default"] and not f["type"].startswith("Option<"):
            required.append(f["name"])
    out = {"type": "object", "properties": props}
    if required:
        out["required"] = required
    if s["closed"]:
        out["additionalProperties"] = False
    return out


def ref(name: str) -> dict:
    return {"$ref": f"#/components/schemas/{name}"}


def obj(required: list, props: dict | None = None) -> dict:
    """An open object: documents may carry more fields than listed."""
    p = {k: {"type": "string"} for k in required}
    p.update(props or {})
    return {"type": "object", "required": required, "properties": p}


TS = {"type": "integer", "description": "Unix time in milliseconds"}
# Server-attested origin of a mapping revision (crates/server/src/api_provenance.rs).
ORIGIN = {
    "type": "string",
    "description": "deterministic | model (a cited suggestion's draft unchanged), edited-from:<suggestionId>, or author (no suggestion cited)",
    "pattern": "^(deterministic|model|author|edited-from:sug_[0-9a-f]+)$",
}
NULLABLE_TS = {"anyOf": [TS, {"type": "null"}]}
# One obligation result of a verification report (proof status and empirical evidence apart).
OBLIGATION = {
    "type": "object",
    "required": ["id", "kind", "status"],
    "properties": {
        "id": {"type": "string"},
        "kind": {"type": "string"},
        "status": {"type": "string", "enum": ["PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN"]},
        "reason": {"type": ["string", "null"]},
        "empirical": {
            "type": ["object", "null"],
            "required": ["status", "samples", "seed"],
            "properties": {
                "status": {"type": "string", "enum": ["TESTED_PASS", "TESTED_FAIL"]},
                "samples": {"type": "integer"},
                "seed": {"type": "integer"},
            },
        },
        "narrowed": {"type": "array", "items": {"type": "string"}},
        "overApproximated": {"type": "array", "items": {"type": "string"}},
        "elapsedMs": {"type": "integer"},
    },
}
# Read-only fields computed on every read (never stored; the verdict is never rewritten).
STALENESS = {
    "stale": {
        "type": "boolean",
        "description": "The result no longer stands: invalidated by a drift check, or proved under another semantics, compiler or solver",
    },
    "staleReason": {"type": ["string", "null"]},
    "gate": {
        "type": "object",
        "description": "Whether this job may gate compilation and bundle export, and why not",
        "required": ["eligible", "reason"],
        "properties": {"eligible": {"type": "boolean"}, "reason": {"type": ["string", "null"]}},
    },
}
JOB_KIND = {"type": "string", "enum": ["verification", "compile", "drift", "bundle_replay"]}
JOB_STATE = {"type": "string", "enum": ["queued", "running", "succeeded", "failed", "cancelled"]}
STRINGS = {"type": "array", "items": {"type": "string"}}
COUNT = {"type": "integer", "minimum": 0}
# Why a job failed: the same stable codes as a problem.
JOB_ERROR = {
    "anyOf": [
        {
            "type": "object",
            "required": ["code", "message"],
            "properties": {"code": ref("ErrorCode"), "message": {"type": "string"}},
        },
        {"type": "null"},
    ]
}
NULLABLE_STRING = {"type": ["string", "null"]}
# One diagnostic of an importer, the mapping parser or the type checker.
DIAGNOSTICS = {
    "type": "array",
    "items": obj(["code", "severity", "message"], {"severity": {"type": "string", "enum": ["error", "warning", "info"]}, "path": {"type": "string"}}),
}
# A construct the importer kept but could not model.
UNSUPPORTED = {"type": "array", "items": obj(["path", "keyword", "reason"], {"value": {}})}
RESPONSES = {
    "Capabilities": obj(
        ["semantics", "irVersion", "schemaFormats", "modes", "statuses", "empiricalStatuses", "compileTargets", "limits", "modelProvider"],
        {
            "schemaFormats": STRINGS,
            "modes": STRINGS,
            "statuses": STRINGS,
            "empiricalStatuses": STRINGS,
            "proofFragment": {"type": "object", "additionalProperties": STRINGS},
            "compileTargets": STRINGS,
            "defaultProfile": {"type": "object"},
            "profileCeiling": {"type": "object"},
            "limits": {"type": "object"},
        },
    ),
    "Toolchains": obj(
        ["compiler", "semantics", "solver", "wasmRuntimeDigest", "metadataBackend"],
        {
            "solver": {"type": ["object", "null"], "description": "name, version and mode of the configured solver"},
            "wasmRuntimeDigest": NULLABLE_STRING,
        },
    ),
    "WorkerPools": {
        "type": "object",
        "required": ["pools"],
        "properties": {
            "pools": {
                "type": "array",
                "items": obj(
                    ["name", "role", "workers", "queued", "running", "succeeded", "failed", "cancelled"],
                    {k: COUNT for k in ("workers", "queued", "running", "succeeded", "failed", "cancelled")},
                ),
            }
        },
    },
    "SchemaDiagnostics": {
        "type": "object",
        "required": ["diagnostics", "unsupported"],
        "properties": {"diagnostics": DIAGNOSTICS, "unsupported": UNSUPPORTED},
    },
    "MappingCheck": {
        "type": "object",
        "required": ["ok", "irDigest", "diagnostics"],
        "properties": {"ok": {"type": "boolean"}, "irDigest": NULLABLE_STRING, "diagnostics": DIAGNOSTICS},
    },
    "ObligationPlan": obj(
        ["mappingVersionId", "mode", "irDigest", "obligations", "assumptions"],
        {"obligations": STRINGS, "assumptions": STRINGS, "defaultProfile": {"type": "object"}},
    ),
    "TestReport": obj(
        ["fixturesPassed", "fixturesFailed", "differentialCases", "differentialMismatches", "backend", "seed"],
        {
            "fixturesPassed": COUNT,
            "fixturesFailed": STRINGS,
            "differentialCases": COUNT,
            "differentialMismatches": {"type": "array"},
            "seed": COUNT,
            "warnings": STRINGS,
        },
    ),
    "Witnesses": {
        "type": "object",
        "required": ["items"],
        "properties": {
            "items": {
                "type": "array",
                "items": obj(
                    ["obligation", "source", "witness"],
                    {
                        "source": {"type": "string", "enum": ["solver", "empirical"]},
                        "witness": obj(
                            ["inputs", "explanation", "validated"],
                            {"inputs": {"type": "array"}, "observed": {}, "validated": {"type": "boolean"}},
                        ),
                    },
                ),
            }
        },
    },
    "CompileDiagnostics": {
        "type": "object",
        "required": ["state", "error", "diagnostics"],
        "properties": {
            "state": JOB_STATE,
            "error": JOB_ERROR,
            "diagnostics": {"type": ["array", "null"], "items": {"type": "object"}},
        },
    },
    "BundleManifest": {
        "type": "object",
        "description": "The bundle's manifest.json; its schema is schemas/bundle/manifest.v1.json",
        "required": ["kind", "irDigest", "files"],
        "properties": {"kind": {"const": "contractlens.bundle/v1"}, "irDigest": {"type": "string"}, "files": {"type": "array"}},
    },
    "WebhookReceipt": obj(
        ["accepted", "id", "events", "driftJobs"], {"accepted": {"const": True}, "events": STRINGS, "driftJobs": STRINGS}
    ),
    "Project": obj(
        ["id", "name", "createdBy"],
        {
            "createdAt": TS,
            "members": {
                "type": "object",
                "additionalProperties": {"type": "string", "enum": ["Owner", "Admin", "Reviewer", "Developer", "Operator", "Service"]},
            },
            "aiConsent": {"type": "string", "enum": ["off", "local", "external"]},
            "allowSelfApproval": {"type": "boolean"},
            "policyVersion": {"type": "integer"},
            "policyHash": {"type": "string"},
            "legalHold": ref("LegalHold"),
        },
    ),
    "Policy": obj(
        ["hash"],
        {
            "version": {"type": "integer"},
            "aiConsent": {"type": "string", "enum": ["off", "local", "external"]},
            "allowSelfApproval": {"type": "boolean"},
            "requireVerified": {"type": "boolean"},
            "strictGate": {"type": "boolean"},
            "requireSignature": {"type": "boolean"},
            "retention": ref("RetentionPolicy"),
            "domainReviewers": {"type": "array", "items": {"type": "string"}},
            "updatedAt": NULLABLE_TS,
            "updatedBy": {"type": ["string", "null"]},
        },
    ),
    "PolicyVersion": obj(
        ["id", "projectId", "hash", "changedBy"],
        {"version": {"type": "integer"}, "policy": {"type": "object"}, "changes": {"type": "object"}, "changedAt": TS},
    ),
    "ApprovalRequest": obj(
        ["id", "projectId", "action", "targetId", "requestedBy", "state"],
        {
            "action": {"type": "string", "enum": ["compile-unverified", "bundle-unverified", "loss-acceptance"]},
            "targetKind": {"type": "string", "enum": ["mapping_version", "mapping_revision"]},
            "targetDigest": {"type": ["string", "null"]},
            "state": {"type": "string", "enum": ["pending", "approved", "denied", "expired"]},
            "expired": {"type": "boolean"},
            "weakenings": {"type": ["array", "null"]},
            "approvedBy": {"type": ["string", "null"]},
            "approvedAt": NULLABLE_TS,
            "deniedBy": {"type": ["string", "null"]},
            "deniedAt": NULLABLE_TS,
            "createdAt": TS,
            "expiresAt": TS,
        },
    ),
    "AnnotationSet": obj(
        ["id", "projectId", "schemaRevisionId", "sourceDigest", "state", "createdBy"],
        {
            "fields": {"type": "object"},
            "state": {"type": "string", "enum": ["pending", "approved", "revoked"]},
            "approvedBy": {"type": ["string", "null"]},
            "approvedAt": NULLABLE_TS,
            "revokedBy": {"type": ["string", "null"]},
            "revokedAt": NULLABLE_TS,
            "createdAt": TS,
        },
    ),
    "LegalHold": obj(["setBy", "reason"], {"setAt": TS}),
    "Retention": {
        "type": "object",
        "required": ["projectId", "policy", "defaults", "min", "max", "legalHold"],
        "properties": {
            "projectId": {"type": "string"},
            "policy": {
                "allOf": [ref("RetentionPolicy")],
                "description": "The periods in force: those of the project policy within the server limits",
            },
            "configured": {
                "allOf": [ref("RetentionPolicy")],
                "description": "The periods in the project policy, before the server limits apply",
            },
            "defaults": ref("RetentionPolicy"),
            "min": ref("RetentionPolicy"),
            "max": ref("RetentionPolicy"),
            "legalHold": {"anyOf": [ref("LegalHold"), {"type": "null"}]},
        },
    },
    "Deletion": {
        "type": "object",
        "required": ["id", "deleted"],
        "properties": {
            "id": {"type": "string"},
            "deleted": {"type": "object", "additionalProperties": {"type": "integer"}, "description": "Deleted documents by kind"},
            "casObjects": {"type": "string"},
        },
    },
    "MaintenanceReport": {
        "type": "object",
        "required": ["dryRun", "skipped", "sweep", "reap"],
        "properties": {
            "dryRun": {"type": "boolean"},
            "skipped": {"type": "boolean", "description": "Another process was running maintenance; nothing was done"},
            "sweep": {
                "type": "object",
                "properties": {
                    "projects": {"type": "integer"},
                    "held": {"type": "integer"},
                    "expired": {"type": "object", "additionalProperties": {"type": "integer"}},
                },
            },
            "reap": {"type": "object", "additionalProperties": {"type": ["integer", "boolean"]}},
        },
    },
    "ApprovedRef": obj(
        ["id", "projectId", "uri", "sha256", "textRef", "approvedBy"],
        {"size": {"type": "integer"}, "approvedAt": TS, "revokedAt": NULLABLE_TS, "revokedBy": {"type": ["string", "null"]}},
    ),
    "Schema": obj(
        ["id", "projectId", "name"], {"latestRevision": {"type": "integer"}, "latestRevisionId": {"type": "string"}, "createdAt": TS}
    ),
    "SchemaRevision": obj(
        ["id", "projectId", "schemaId", "format", "digest"],
        {
            "revision": {"type": "integer"},
            "createdAt": TS,
            "ir": {"type": "object"},
            "diagnostics": {"type": "array"},
            "unsupported": {"type": "array"},
            "sourceDigest": {"type": "string"},
            "sourceUri": {"type": ["string", "null"]},
            "namespace": {"type": ["string", "null"]},
            "limits": {"type": "object"},
            "importerVersion": {"type": "string"},
            "approvedRefs": {"type": "array", "items": obj(["id", "uri", "sha256"])},
        },
    ),
    "SchemaWithRevision": {
        "type": "object",
        "required": ["schema", "revision"],
        "properties": {"schema": ref("Schema"), "revision": ref("SchemaRevision")},
    },
    "Mapping": obj(
        ["id", "projectId", "name"], {"latestRevision": {"type": "integer"}, "latestRevisionId": {"type": "string"}, "createdAt": TS}
    ),
    "MappingRevision": obj(
        ["id", "projectId", "mappingId", "text"],
        {
            "revision": {"type": "integer"},
            "ok": {"type": "boolean"},
            "irDigest": {"type": ["string", "null"]},
            "diagnostics": {"type": "array"},
            "createdAt": TS,
            "createdBy": {"type": "string"},
            "origin": ORIGIN,
            "suggestionId": {"type": ["string", "null"]},
            "suggestionOrigin": {"type": "string", "enum": ["deterministic", "model"]},
        },
    ),
    "MappingWithRevision": {
        "type": "object",
        "required": ["mapping", "revision"],
        "properties": {"mapping": ref("Mapping"), "revision": ref("MappingRevision")},
    },
    "MappingVersion": obj(
        ["id", "projectId", "mappingId", "revisionId", "irDigest", "approvedBy"],
        {
            "approvedAt": TS,
            "immutable": {"const": True},
            "revokedAt": NULLABLE_TS,
            "revokedBy": {"type": "string"},
            "revokeReason": {"type": "string"},
            "weakenings": {
                "type": "array",
                "description": "Contract weakenings against baseVersionId, reviewed by domainReview",
                "items": obj(["kind", "at", "detail"]),
            },
            "baseVersionId": {"type": ["string", "null"]},
            "domainReview": {"type": ["object", "null"]},
            "note": {"type": ["string", "null"]},
            "origin": ORIGIN,
            "suggestionId": {"type": ["string", "null"]},
            "revisionAuthor": {"type": "string"},
        },
    ),
    "Job": obj(
        ["id", "projectId", "kind", "state"],
        {
            "kind": JOB_KIND,
            "state": JOB_STATE,
            "input": {"type": "object"},
            "result": {"type": ["object", "null"]},
            "error": JOB_ERROR,
            "attempts": {"type": "integer"},
            "cancelRequested": {"type": "boolean"},
            "createdAt": TS,
            "staleAt": {**NULLABLE_TS, "description": "Set when a drift check invalidated this result; gates refuse stale jobs"},
            "purgedAt": {**TS, "description": "Set when retention expired the result (a tombstone: result is null)"},
            "purgedVerdict": {"type": ["string", "null"]},
            "purgeReason": {"type": "string"},
            "policyVersion": {"type": "integer"},
            "policyHash": {"type": "string"},
            "releases": {"type": "integer", "description": "Times a draining worker handed the job back to the queue"},
            **STALENESS,
        },
    ),
    # GET /verification-jobs/{id}: the stored job plus the read-only staleness and gate view.
    "JobView": {"allOf": [ref("Job"), {"type": "object", "required": ["stale", "staleReason", "gate"], "properties": STALENESS}]},
    "JobSummary": obj(
        ["id", "kind", "state", "stale", "staleReason", "gate"],
        {
            "kind": JOB_KIND,
            "state": JOB_STATE,
            "verdict": {"type": ["string", "null"]},
            "createdAt": TS,
            **STALENESS,
        },
    ),
    "JobObligations": obj(
        ["jobId", "kind", "state", "verdict", "stale", "staleReason", "gate", "obligations"],
        {
            "kind": JOB_KIND,
            "state": JOB_STATE,
            "verdict": {"type": ["string", "null"], "enum": ["verified", "rejected", "inconclusive", None]},
            "summary": {"type": ["object", "null"]},
            "assumptions": {"type": ["array", "null"], "items": {"type": "string"}},
            "solver": {"type": ["object", "null"]},
            "profile": {"type": ["object", "null"]},
            "semantics": {"type": ["string", "null"], "description": "Verifier semantics the result is bound to"},
            "compiler": {"type": ["string", "null"], "description": "Compiler version the result is bound to"},
            "irDigests": {"type": "array", "items": {"type": "string"}},
            "versionIds": {"type": "array", "items": {"type": "string"}},
            "narrowedScope": {"type": "array", "items": {"type": "string"}},
            "obligations": {"type": ["array", "null"], "items": OBLIGATION},
            **STALENESS,
        },
    ),
    "ProjectJob": obj(
        ["id", "kind", "state"],
        {
            "kind": JOB_KIND,
            "state": JOB_STATE,
            "verdict": {"type": ["string", "null"]},
            "versionId": {"type": ["string", "null"]},
            "createdAt": TS,
            "stale": {"type": "boolean"},
            "staleReason": {"type": ["string", "null"]},
        },
    ),
    "CompileArtifacts": obj(
        ["state"],
        {
            "artifacts": {"type": ["array", "null"]},
            "verificationJobId": {"type": ["string", "null"]},
            "stale": {"type": "boolean"},
            "staleReason": {"type": ["string", "null"]},
            "unverified": {"type": "boolean"},
        },
    ),
    "WebhookEvent": obj(
        ["id", "projectId", "provider"],
        {"delivery": {"type": "string"}, "auth": {"type": "string", "enum": ["hmac", "gitlab-token"]}, "receivedAt": TS},
    ),
    "Composition": obj(
        ["id", "projectId", "name", "verificationJobId"],
        {"stages": {"type": "array", "items": {"type": "string"}}, "warnings": {"type": "array", "items": {"type": "string"}}},
    ),
    "CompositionWithJob": {
        "type": "object",
        "required": ["composition", "job"],
        "properties": {"composition": ref("Composition"), "job": ref("Job")},
    },
    "DriftCheck": obj(
        ["id", "projectId", "fromRevisionId", "toRevisionId"],
        {
            "diff": {},
            "affectedMappingVersions": {
                "type": "array",
                "items": obj(
                    ["mappingVersionId", "status"],
                    {
                        "status": {"type": "string", "enum": ["breaking", "reverify"]},
                        "staleProof": {"type": "boolean"},
                        "staleJobs": {"type": "array", "items": {"type": "string"}},
                        "staleBundles": {"type": "array", "items": {"type": "string"}},
                        "impactedObligations": {
                            "type": "array",
                            "items": obj(
                                ["entity", "path", "kind", "role"],
                                {
                                    "impact": {
                                        "type": "string",
                                        "enum": ["breaking", "narrowing", "widening", "reverify", "neutral"],
                                    },
                                    "breaking": {"type": "boolean"},
                                    "obligations": {"type": "array", "items": {"type": "string"}},
                                    "nodes": {"type": "array", "items": obj(["output", "at"])},
                                },
                            ),
                        },
                    },
                ),
            },
        },
    ),
    "Bundle": obj(
        ["id", "projectId", "mappingVersionId", "verificationJobId", "sha256"],
        {
            "sha256": {"type": ["string", "null"], "description": "Null once retention expired the bundle"},
            "size": {"type": "integer"},
            "signed": {"type": "boolean"},
            "createdAt": TS,
            "purgedAt": TS,
            "purgeReason": {"type": "string"},
            "stale": {"type": "boolean"},
            "staleReason": {"type": ["string", "null"]},
            "unverified": {"type": "boolean"},
            "policyVersion": {"type": "integer"},
            "policyHash": {"type": "string"},
        },
    ),
    "WebhookBinding": obj(
        ["id", "projectId", "provider", "repository", "secretRef", "createdBy"],
        {"createdAt": TS, "auth": {"type": "string", "enum": ["hmac", "gitlab-token"]}},
    ),
    "AuditEvent": obj(["id", "projectId", "principal", "action", "target"], {"at": TS, "details": {"type": "object"}}),
    "Validation": {
        "type": "object",
        "required": ["valid", "diagnostics"],
        "properties": {
            "valid": {"type": "boolean"},
            "message": {"type": "string", "description": "Why the text was refused (valid: false)"},
            "digest": {"type": "string"},
            "diagnostics": DIAGNOSTICS,
            "unsupported": UNSUPPORTED,
            "entities": STRINGS,
        },
    },
    "BundleVerification": {
        "type": "object",
        "required": ["valid"],
        "properties": {
            "valid": {"type": "boolean"},
            "jobId": {"type": "string", "description": "The bundle_replay job (replay requests only)"},
            "pending": {"type": "boolean", "description": "The replay job is still running; poll the job"},
            "message": {"type": "string"},
        },
    },
    "ProjectQuota": obj(
        ["projectId", "limits", "usage"],
        {
            "limits": obj(
                ["maxQueuedJobs", "maxRunningJobs", "maxStorageBytes", "maxModelCallsPerDay"],
                {
                    "maxQueuedJobs": {"type": "integer"},
                    "maxRunningJobs": {"type": "integer"},
                    "maxStorageBytes": {"type": "integer", "description": "0 means unlimited"},
                    "maxModelCallsPerDay": {"type": "integer"},
                },
            ),
            "overrides": {"type": "object", "description": "Per-project values an instance operator set"},
            "usage": obj(
                ["storageBytes", "modelCallsToday"],
                {
                    "storageBytes": {"type": "integer"},
                    "modelCallsToday": {"type": "integer"},
                },
            ),
        },
    ),
    "ServicePrincipal": obj(
        ["id", "projectId", "name", "principal", "role", "expiresAt", "createdBy"],
        {
            "principal": {"type": "string", "description": "svc:<id>, the member name in the project"},
            "role": {"type": "string", "enum": ["Developer", "Operator", "Service"]},
            "createdAt": TS,
            "expiresAt": TS,
            "rotatedAt": TS,
            "revokedAt": NULLABLE_TS,
            "revokedBy": {"type": "string"},
            "token": {"type": "string", "description": "Returned once, on create and rotate; only its hash is stored"},
        },
    ),
    # AI-assisted suggestions and repairs (crates/server/src/ai.rs; CL-FR-09, CL-FR-27).
    "Evidence": {
        "type": "object",
        "required": ["kind", "ref"],
        "properties": {
            "kind": {"type": "string", "enum": ["source_field", "target_field", "annotation", "rule"]},
            "ref": {"type": "string"},
        },
    },
    "SourceRef": obj(
        ["schema", "schemaRevisionId", "path"],
        {
            "exists": {"type": "boolean", "description": "Whether the source schema revision has this path"},
            "loc": {"type": ["object", "null"], "description": "Importer source location (pointer, line)"},
        },
    ),
    "TypeCheck": {
        "type": "object",
        "required": ["ok", "diagnostics"],
        "properties": {"ok": {"type": "boolean"}, "diagnostics": {"type": "array", "items": {"type": "object"}}},
    },
    "SuggestionQuestion": obj(["about", "text"]),
    "SuggestionCandidate": obj(
        ["target", "origin"],
        {
            "expr": {"type": "object", "description": "DSL expression AST"},
            "origin": {"type": "string", "enum": ["deterministic", "model"]},
            "rank": {"type": "integer", "minimum": 1},
            "score": {"type": "integer"},
            "exact": {"type": "boolean"},
            "selected": {"type": "boolean", "description": "Projected into the draft"},
            "confidence": {"type": "number", "minimum": 0, "maximum": 1},
            "evidence": {"type": "array", "items": ref("Evidence")},
            "sourceRefs": {"type": "array", "items": ref("SourceRef")},
            "typeCheck": ref("TypeCheck"),
        },
    ),
    "Suggestion": obj(
        ["suggestionId", "origin", "draft"],
        {
            "origin": {"type": "string", "enum": ["deterministic", "model"]},
            "draftDigest": {"type": "string", "description": "sha256 of the draft, recorded; a revision citing suggestionId with this exact text gets this origin"},
            "provider": {},
            "locality": {"type": ["string", "null"], "enum": ["local", "external", None]},
            "redactions": {"type": "integer"},
            "source": obj(["ref", "schemaRevisionId"]),
            "target": obj(["ref", "schemaRevisionId"]),
            "candidates": {"type": "array", "items": ref("SuggestionCandidate")},
            "questions": {"type": "array", "items": ref("SuggestionQuestion")},
            "rejected": {"type": "array", "items": {"type": "object"}},
            "notes": {"type": "array", "items": {"type": "string"}},
            "draft": {"type": "string", "description": "YAML projection of the selected candidates; never stored"},
            "typeCheck": ref("TypeCheck"),
            "weakensContract": {"type": "boolean"},
            "weakenings": {"type": "array", "items": {"type": "string"}},
            "reviewRequired": {"const": True},
            "stored": {"const": False},
        },
    ),
    "RepairCandidates": obj(
        ["jobId", "origin"],
        {
            "obligation": {"type": ["string", "null"]},
            "origin": {"type": "string", "enum": ["deterministic", "model"]},
            "repairs": {"type": "array", "items": {"type": "object"}, "description": "Deterministic repair templates"},
            "candidates": {
                "type": "array",
                "items": obj(
                    ["origin", "summary"],
                    {
                        "origin": {"const": "model"},
                        "patch": {"type": "object"},
                        "weakensContract": {"type": "boolean"},
                        "weakenings": {"type": "array", "items": {"type": "string"}},
                        "reviewerRole": {"type": "string", "enum": ["none", "domain_reviewer", "target_schema_owner"]},
                        "evidence": {"type": "array", "items": ref("Evidence")},
                        "questions": {"type": "array", "items": ref("SuggestionQuestion")},
                        "typeCheck": ref("TypeCheck"),
                        "dryRun": {"type": ["object", "null"], "description": "Bounded re-verification; not stored, not a gate"},
                        "requiresReview": {"const": True},
                        "requiresRerun": {"const": True},
                    },
                ),
            },
            "questions": {"type": "array", "items": ref("SuggestionQuestion")},
            "rejected": {"type": "array", "items": {"type": "object"}},
            "reviewRequired": {"const": True},
            "stored": {"const": False},
        },
    ),
}
for item in [
    "Project",
    "Schema",
    "SchemaRevision",
    "Mapping",
    "MappingRevision",
    "MappingVersion",
    "Job",
    "JobSummary",
    "Composition",
    "AuditEvent",
    "WebhookBinding",
    "PolicyVersion",
    "ApprovalRequest",
    "AnnotationSet",
    "ApprovedRef",
    "DriftCheck",
    "WebhookEvent",
    "ProjectJob",
    "Bundle",
    "ServicePrincipal",
]:
    RESPONSES[item + "Page"] = {
        "type": "object",
        "required": ["items", "nextCursor"],
        "properties": {"items": {"type": "array", "items": ref(item)}, "nextCursor": {"type": ["string", "null"]}},
    }

# Response document of each handler (component name). Handlers missing here fail generation.
RESPONSE_OF = {
    "capabilities": "Capabilities",
    "toolchains": "Toolchains",
    "worker_pools": "WorkerPools",
    "create_project": "Project",
    "list_projects": "ProjectPage",
    "get_project": "Project",
    "patch_project": "Project",
    "get_policy": "Policy",
    "put_policy": "Policy",
    "list_policy_versions": "PolicyVersionPage",
    "create_approval_request": "ApprovalRequest",
    "list_approval_requests": "ApprovalRequestPage",
    "get_approval_request": "ApprovalRequest",
    "approve_approval_request": "ApprovalRequest",
    "deny_approval_request": "ApprovalRequest",
    "create_approved_ref": "ApprovedRef",
    "list_approved_refs": "ApprovedRefPage",
    "get_approved_ref": "ApprovedRef",
    "revoke_approved_ref": "ApprovedRef",
    "list_project_jobs": "ProjectJobPage",
    "list_webhook_events": "WebhookEventPage",
    "list_drift_checks": "DriftCheckPage",
    "create_annotation_set": "AnnotationSet",
    "list_annotation_sets": "AnnotationSetPage",
    "get_annotation_set": "AnnotationSet",
    "approve_annotation_set": "AnnotationSet",
    "revoke_annotation_set": "AnnotationSet",
    "list_version_bundles": "BundlePage",
    "set_member": "Project",
    "list_audit": "AuditEventPage",
    "export_audit": None,
    "create_schema": "SchemaWithRevision",
    "list_schemas": "SchemaPage",
    "get_schema": "Schema",
    "list_schema_revisions": "SchemaRevisionPage",
    "add_schema_revision": "SchemaRevision",
    "validate_schema": "Validation",
    "get_schema_revision": "SchemaRevision",
    "schema_revision_diagnostics": "SchemaDiagnostics",
    "create_mapping": "MappingWithRevision",
    "list_mappings": "MappingPage",
    "get_mapping": "Mapping",
    "list_mapping_revisions": "MappingRevisionPage",
    "add_mapping_revision": "MappingRevision",
    "validate_mapping": "MappingCheck",
    "suggest_mapping": "Suggestion",
    "approve_mapping": "MappingVersion",
    "list_versions": "MappingVersionPage",
    "get_version": "MappingVersion",
    "create_verification_job": "Job",
    "plan_obligations": "ObligationPlan",
    "revoke_version": "MappingVersion",
    "list_version_jobs": "JobSummaryPage",
    "create_compile_job": "Job",
    "test_version": "TestReport",
    "create_bundle": "Bundle",
    "get_job": "JobView",
    "job_events": None,
    "job_obligations": "JobObligations",
    "job_witnesses": "Witnesses",
    "job_repairs": "RepairCandidates",
    "cancel_job": "Job",
    "compile_diagnostics": "CompileDiagnostics",
    "compile_artifacts": "CompileArtifacts",
    "download_artifact": None,
    "create_composition": "CompositionWithJob",
    "list_compositions": "CompositionPage",
    "get_composition": "Composition",
    "composition_obligations": "JobObligations",
    "create_drift_check": "DriftCheck",
    "drift_results": "DriftCheck",
    "get_bundle": "Bundle",
    "bundle_manifest": "BundleManifest",
    "bundle_download": None,
    "bundle_verify": "BundleVerification",
    "create_webhook_binding": "WebhookBinding",
    "list_webhook_bindings": "WebhookBindingPage",
    "webhook": "WebhookReceipt",
    "get_retention": "Retention",
    "set_retention": "Retention",
    "set_legal_hold": "Retention",
    "delete_project": "Deletion",
    "delete_schema": "Deletion",
    "delete_bundle": "Deletion",
    "run_maintenance": "MaintenanceReport",
    "get_quota": "ProjectQuota",
    "put_quota": "ProjectQuota",
    "create_service_principal": "ServicePrincipal",
    "list_service_principals": "ServicePrincipalPage",
    "rotate_service_principal": "ServicePrincipal",
    "revoke_service_principal": "ServicePrincipal",
}
STATUS_TEXT = {"200": "OK", "201": "Created", "202": "Accepted"}


def handlers(src: str) -> dict:
    """Handler source by name (from `async fn name(` to the next top-level item)."""
    out = {}
    for m in re.finditer(r"^(?:pub(?:\(crate\))? )?async fn (\w+)\((.*?)^\}", src, re.S | re.M):
        out[m.group(1)] = m.group(0)
    return out


def success(fn: str, code: str) -> dict:
    codes = set()
    if "created(" in code:
        codes.add("201")
    # record_webhook builds the 202 answer of an accepted webhook delivery.
    if "enqueue(" in code or "StatusCode::ACCEPTED" in code or "record_webhook(" in code:
        codes.add("202")
    if re.search(r"-> ApiResult<Json<", code) or re.search(r"Ok\(Json\(", code) or not codes:
        codes.add("200")
    if fn == "cancel_job":
        codes = {"200"}
    media = "application/json"
    if "text/event-stream" in code or "Sse::new" in code:
        media = "text/event-stream"
    for m in ("application/zip", "application/octet-stream", "application/x-ndjson"):
        if m in code:
            media = m
    if fn not in RESPONSE_OF:
        raise SystemExit(f"gen-openapi: add a response schema for handler {fn} to RESPONSE_OF")
    comp = RESPONSE_OF[fn]
    content = {media: {"schema": ref(comp)}} if comp else {media: {}}
    if fn == "cancel_job":
        desc = "The job (a state-only view without input, result or error for callers without read access)"
        return {"200": {"description": desc, "content": content}}
    return {c: {"description": STATUS_TEXT[c], "content": content} for c in sorted(codes)}


def request_body(code: str) -> dict | None:
    m = re.search(r"let (?:mut )?\w+: (\w+) = ", code)
    if not m or m.group(1) not in STRUCTS:
        return None
    name = m.group(1)
    COMPONENTS[name] = struct_schema(name)
    return {
        "required": "raw.is_empty()" not in code,
        "content": {"application/json": {"schema": ref(name)}},
    }


def problem_codes() -> list:
    src = (root / "crates/server/src/problem.rs").read_text(encoding="utf-8")
    codes = re.search(r"pub const CODES: &\[&str\] = &\[(.*?)\];", src, re.S)
    if not codes:
        raise SystemExit("gen-openapi: no CODES table in problem.rs")
    return sorted(set(re.findall(r'"([A-Z_]+)"', codes.group(1))))


def build() -> dict:
    src = API.read_text(encoding="utf-8")
    hs = {}
    for path in (*API_MODULES, AI, AUTH, QUOTA, RETENTION, API):
        hs.update(handlers(path.read_text(encoding="utf-8")))
    # Only the /v1 router; the operational endpoints outside it are not part of the API.
    v1 = src[src.index("let v1 = Router::new()") : src.index('.route("/openapi.json"')]
    paths = {}
    for m in re.finditer(r'\.route\(\s*"([^"]+)",\s*([^)]+\)(?:\s*\.\w+\([^)]+\))*),?\s*\)', v1):
        p, h = m.group(1), m.group(2)
        if p == "/openapi.json":
            continue
        ops = {}
        for meth, fn in re.findall(r"(get|post|put|patch|delete)\((\w+)\)", h):
            code = hs[fn]
            params = [{"name": n, "in": "path", "required": True, "schema": {"type": "string"}} for n in re.findall(r"\{(\w+)\}", p)]
            op = {
                "operationId": fn,
                "parameters": params,
                "responses": {
                    **success(fn, code),
                    "default": {
                        "description": "Problem",
                        "content": {"application/problem+json": {"schema": ref("Problem")}},
                    },
                },
            }
            if fn == "job_events":
                op["parameters"].append({"name": "Last-Event-ID", "in": "header", "required": False, "schema": {"type": "string"}})
                op["parameters"].append({"name": "after", "in": "query", "required": False, "schema": {"type": "integer", "minimum": 0}})
                op["responses"]["200"]["description"] = "Server-sent events; resume with Last-Event-ID"
            if "Query(q): Query<Page>" in code or "Query<crate::api::Page>" in code or "Query(q): Query<JobQuery>" in code:
                op["parameters"].append({"name": "cursor", "in": "query", "required": False, "schema": {"type": "string"}})
                op["parameters"].append(
                    {"name": "limit", "in": "query", "required": False, "schema": {"type": "integer", "minimum": 1, "maximum": 200}}
                )
            if "Query<CascadeQuery>" in code:
                op["parameters"].append({"name": "cascade", "in": "query", "required": False, "schema": {"type": "boolean"}})
            if "Query(q): Query<JobQuery>" in code:
                op["parameters"].append(
                    {
                        "name": "kind",
                        "in": "query",
                        "required": False,
                        "schema": JOB_KIND,
                    }
                )
                op["parameters"].append(
                    {
                        "name": "state",
                        "in": "query",
                        "required": False,
                        "schema": JOB_STATE,
                    }
                )
            if meth in ("post", "put", "patch"):
                if "idem_begin(" in code or "enqueue(" in code:
                    op["parameters"].append(
                        {
                            "name": "Idempotency-Key",
                            "in": "header",
                            "required": False,
                            "schema": {"type": "string", "minLength": 1, "maxLength": 200},
                        }
                    )
                if fn == "webhook":
                    op["security"] = []
                    op["requestBody"] = {"required": True, "content": {"application/json": {"schema": {}}}}
                else:
                    rb = request_body(code)
                    if rb:
                        op["requestBody"] = rb
            ops[meth] = op
        if not ops:
            raise SystemExit(f"gen-openapi: no operations parsed for route {p}")
        paths.setdefault("/v1" + p, {}).update(ops)
    schemas = {
        "ErrorCode": {"type": "string", "description": "Stable error code (spec 17.1)", "enum": problem_codes()},
        "Problem": {
            "type": "object",
            "required": ["type", "title", "status", "code", "detail", "requestId", "errors"],
            "properties": {
                "type": {"type": "string"},
                "title": {"type": "string"},
                "status": {"type": "integer"},
                "code": {"type": "string", "enum": problem_codes()},
                "detail": {"type": "string"},
                "requestId": {"type": "string"},
                "errors": {"type": "array", "items": {"type": "object"}},
            },
        }
    }
    schemas.update(RESPONSES)
    schemas.update({k: v for k, v in COMPONENTS.items() if v is not None})
    return {
        "openapi": "3.1.0",
        "info": {"title": "ContractLens API", "version": "1.0.0"},
        "security": [{"bearer": []}],
        "components": {
            "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}},
            "schemas": dict(sorted(schemas.items())),
        },
        "paths": paths,
    }


def main() -> int:
    text = json.dumps(build(), indent=2) + "\n"
    if "--check" in sys.argv[1:]:
        if OUT.read_text(encoding="utf-8") != text:
            print("schemas/openapi.json is out of date: run python scripts/gen-openapi.py", file=sys.stderr)
            return 1
        print("schemas/openapi.json is up to date")
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"{text.count('operationId')} operations")
    return 0


if __name__ == "__main__":
    sys.exit(main())
