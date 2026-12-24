"""SDD gate (SD-02, SD-07, SD-09): the machine-readable RTM in specs/traceability.yaml is complete,
consistent with the Master spec and backed by evidence that exists.

The Master spec, the constitution and the feature templates are internal documents of the maintainers.
Their local clone is read from `internal/` or from the directory in CONTRACTLENS_INTERNAL_DIR
(scripts/spec/requirements.py). Without it, in the public CI and for contributors, the checks that need
their text are listed as SKIPPED with the reason; every other check runs as usual. The digests of the
current revisions are public in specs/revision-manifest.json, so approvals are checked in both modes.

Usage:
  python scripts/spec/check.py              gate (PR CI): exit 1 on any error
  python scripts/spec/check.py --report     gate plus the gap list
  python scripts/spec/check.py --rtm md|csv print the full RTM table (requirement -> stage -> feature ->
                                            tests -> evidence -> run artifact -> status)
  python scripts/spec/check.py --release    release gate (SD-09): additionally every requirement must be
                                            `accepted` by the maintainer with an unexpired run artifact and
                                            no gap. Expected to fail until GA; never relax it to pass.
  python scripts/spec/check.py --stamp      after the evidence was rerun for a changed spec, record the
                                            current spec and requirement-text digests
  --root DIR                                check another tree (used by scripts/spec/test_check.py)

What it detects (SD-07): missing feature artifacts, an RTM that does not validate against
scripts/spec/traceability.schema.json, duplicate YAML keys, duplicate or orphan requirement IDs,
unmapped requirements, FR entries that miss the acceptance tests or stage of the spec §19 table,
stale evidence (the spec or a requirement's text changed since the entry was stamped), evidence paths
or test names that do not exist (names are matched on real test definitions, not comments), expired run
artifacts, and unapproved changes (an `accepted` status without a maintainer approval recorded in
specs/approvals.md). Semantic review stays a human step.
"""

from __future__ import annotations

import ast
import csv
import datetime as dt
import hashlib
import io
import json
import re
import sys
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import requirements as reqgen  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
REQS = reqgen.OUT
MANIFEST = reqgen.MANIFEST
TRACE = "specs/traceability.yaml"
APPROVALS = "specs/approvals.md"
PR_TEMPLATE = ".github/pull_request_template.md"
# Relative to the internal documents directory.
SPEC = reqgen.SPEC
CONSTITUTION = reqgen.CONSTITUTION
TEMPLATES = ".specify/templates"
SCHEMA = Path(__file__).resolve().parent / "traceability.schema.json"
THREAT_MODEL = "docs/threat-model.md"
# Feature folders whose plan.md must carry a state model and a threat model (stateful or security-
# relevant features: server API and jobs, MCP, deploy/CI, plugins; spec §16.3 "plan").
STATEFUL_FEATURES = ("specs/006-server-api", "specs/007-mcp", "specs/011-deploy-ci", "specs/013-plugins")
PLAN_SECTIONS = ("state model", "threat model")

# Spec §16.3. `accepted` needs a maintainer approval; agents and CI never set it.
STATUSES = ("planned", "specified", "ready", "implemented", "verified", "accepted", "blocked")
DONE = {"verified", "accepted"}
ID_RE = re.compile(r"^(?:CL-(?:FR|NFR|T)|SD)-\d+$")
RESERVED_KEYS = {"meta", "protocols"}
# Spec §16.3: spec/plan/tasks, contracts, checklists, decisions, test-plan, acceptance; SD-03 adds analyze.
FEATURE_ARTIFACTS = ("spec.md", "plan.md", "tasks.md", "acceptance.md", "decisions.md", "checklist.md", "analyze.md", "test-plan.md")
# SD-06: PR template contains IDs/spec link/tasks/tests, security impact, contract diff, measured evidence.
PR_FIELDS = {
    "requirement IDs": r"requirement ids",
    "spec link": r"spec link",
    "tasks": r"\btasks\b",
    "tests": r"^#+\s*tests\b",
    "security impact": r"security impact",
    "contract diff": r"contract diff",
    "measured evidence": r"measured evidence",
}
# Sections of the Master spec that define IDs (other tables, e.g. §19, only reference them).
DEFINING_SECTIONS = {"CL-FR": "4.", "CL-NFR": "5.", "CL-T": "12.", "SD": "16.4."}
# Checks that read the text of the internal documents; reported as SKIPPED without them.
INTERNAL_CHECKS = (
    f"{REQS} and {MANIFEST} match the Master spec and the constitution",
    "requirement IDs are defined once, in their section of the Master spec",
    "stages and acceptance tests match the Master spec (§15, §19)",
    f"{THREAT_MODEL} covers every threat of the Master spec (§11, §17.3)",
    f"{TEMPLATES} has a template for every feature artifact (§16.1)",
)
NFR_STAGE = 20  # §19: CL-NFR-01…22 are separate stage-20 gates
SD_STAGE = 1  # §15 stage 1 "Repo / CI / SDD": spec guard, exit gate "SD initial"


@dataclass
class Result:
    errors: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    skipped: list[str] = field(default_factory=list)
    trace: dict[str, Any] = field(default_factory=dict)
    reqs: dict[str, Any] = field(default_factory=dict)


class UniqueKeyLoader(yaml.SafeLoader):
    """SafeLoader that rejects duplicate mapping keys instead of silently keeping the last one."""


def _construct_mapping(loader: UniqueKeyLoader, node: yaml.MappingNode, deep: bool = False) -> dict[Any, Any]:
    seen: dict[Any, int] = {}
    for key_node, _ in node.value:
        key = loader.construct_object(key_node, deep=deep)
        if key in seen:
            raise yaml.constructor.ConstructorError(
                None, None, f"duplicate key {key!r} (first on line {seen[key] + 1})", key_node.start_mark
            )
        seen[key] = key_node.start_mark.line
    return yaml.SafeLoader.construct_mapping(loader, node, deep=deep)


UniqueKeyLoader.add_constructor(yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _construct_mapping)


def load_yaml(path: Path) -> Any:
    return yaml.load(path.read_text(encoding="utf-8"), Loader=UniqueKeyLoader)  # noqa: S506 - SafeLoader subclass


def text_digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


# ---------------------------------------------------------------------------------------------
# Master spec parsing


def spec_sections(text: str) -> list[tuple[str, str]]:
    """(section heading, line) for every line of the spec."""
    section = ""
    out = []
    for line in text.splitlines():
        if line.startswith("#"):
            section = line.lstrip("#").strip()
        out.append((section, line))
    return out


def defined_ids(text: str) -> tuple[Counter[str], list[str]]:
    """Count IDs defined in their defining table (§4, §5, §12, §16.4); report IDs defined elsewhere."""
    count: Counter[str] = Counter()
    misplaced: list[str] = []
    for section, line in spec_sections(text):
        m = re.match(r"^\|\s*(CL-(?:FR|NFR|T)-\d+)\s*\|", line) or re.match(r"^-\s*(?:Gate\s+)?(SD-\d+):", line)
        if not m:
            continue
        rid = m.group(1)
        prefix = rid.rsplit("-", 1)[0]
        if section.startswith(DEFINING_SECTIONS[prefix]):
            count[rid] += 1
        elif not section.startswith("19."):
            misplaced.append(f"{rid} (in '{section}')")
    return count, misplaced


def expand_ids(spec: str) -> list[int]:
    """'01/02' -> [1, 2]; '15–18' -> [15..18]; '08/26/31' -> [8, 26, 31]."""
    out: list[int] = []
    for part in spec.split("/"):
        lo, _, hi = part.replace("–", "-").partition("-")
        out.extend(range(int(lo), int(hi or lo) + 1))
    return out


def rtm_table(text: str) -> dict[str, tuple[int, list[str]]]:
    """§19: CL-FR -> (primary stage, required CL-T IDs)."""
    rows = {}
    for section, line in spec_sections(text):
        if not section.startswith("19."):
            continue
        m = re.match(r"^\|\s*(CL-FR-\d+)\s*\|\s*(\d+)\s*\|([^|]*)\|", line)
        if m:
            rows[m.group(1)] = (int(m.group(2)), re.findall(r"CL-T-\d+", m.group(3)))
    return rows


def test_stages(text: str) -> dict[str, int]:
    """§15: the first stage whose exit gate names a CL-T (e.g. 'T15–18')."""
    out: dict[str, int] = {}
    for section, line in spec_sections(text):
        if not section.startswith("15."):
            continue
        m = re.match(r"^\|\s*(\d+)\s", line)
        if not m:
            continue
        gate = line.rstrip().rstrip("|").rsplit("|", 1)[-1]
        for spec in re.findall(r"\bT(\d+(?:[/–-]\d+)*)", gate):
            for n in expand_ids(spec):
                out.setdefault(f"CL-T-{n:02d}", int(m.group(1)))
    return out


def validated_frs(req_text: str) -> list[str]:
    """CL-T text '(FR08/09/34)' or '(FR31–33)' -> the FR IDs it validates."""
    m = re.search(r"\(FR(\d+(?:[/–-]\d+)*)\)", req_text)
    return [f"CL-FR-{n:02d}" for n in expand_ids(m.group(1))] if m else []


def expected_stage(rid: str, rtm: dict[str, tuple[int, list[str]]], tstages: dict[str, int]) -> int | None:
    if rid.startswith("CL-FR-"):
        return rtm[rid][0] if rid in rtm else None
    if rid.startswith("CL-NFR-"):
        return NFR_STAGE
    if rid.startswith("CL-T-"):
        return tstages.get(rid)
    return SD_STAGE


def _split_top(text: str) -> list[str]:
    """Split on commas and ' and ' outside parentheses."""
    parts, depth, cur = [], 0, ""
    i = 0
    while i < len(text):
        ch = text[i]
        depth += ch == "("
        depth -= ch == ")"
        if depth == 0 and (ch == "," or text.startswith(" and ", i)):
            parts.append(cur.strip())
            cur = ""
            i += 1 if ch == "," else 5
            continue
        cur += ch
        i += 1
    parts.append(cur.strip())
    return [x for x in parts if x]


def spec_threats(text: str) -> list[str]:
    """Threats the threat model must cover: every row of the §11 table and every category of the
    §17.3 sentence "Threat model includes ..." (a parenthesised list becomes 'untrusted input: <item>')."""
    out: list[str] = []
    s173 = ""
    for section, line in spec_sections(text):
        if section.startswith("11.") and line.startswith("|"):
            cell = line.strip().strip("|").split("|")[0].strip()
            if cell and not set(cell) <= set("-: ") and cell.lower() != "threat/failure":
                out.append(cell)
        if section.startswith("17.3."):
            s173 += line + "\n"
    m = re.search(r"Threat model includes (.+?)\.(?:\s|$)", s173)
    for item in _split_top(m.group(1)) if m else []:
        sub = re.match(r"^(.*?)\s*\((.*)\)$", item)
        if sub:
            out += [f"untrusted input: {x}" for x in _split_top(sub.group(2))]
        else:
            out.append(item)
    return out


def threat_model_errors(root: Path, spec_text: str | None, reqs: dict[str, Any]) -> list[str]:
    """docs/threat-model.md covers every §11/§17.3 threat; each row names its attacker assumption,
    verification and residual risk, and every cited test exists (ops: threat model check). Without the
    spec text the rows are still checked, but not that they cover every threat."""
    required = spec_threats(spec_text) if spec_text is not None else []
    if spec_text is not None and not required:
        return []
    path = root / THREAT_MODEL
    if not path.exists():
        if spec_text is None:
            return [f"{THREAT_MODEL}: missing"]
        return [f"{THREAT_MODEL}: missing; it must cover the {len(required)} threats of Master spec §11 and §17.3"]
    errors: list[str] = []
    rows: list[dict[str, str]] = []
    header: list[str] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.startswith("|"):
            header = [] if not line.strip() else header
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if all(set(c) <= set("-: ") for c in cells):
            continue
        if not header:
            header = [c.lower() for c in cells]
            continue
        if "verification" in header:
            rows.append(dict(zip(header, cells, strict=False)))
    need_cols = ("threat", "attacker assumption", "verification", "residual risk")
    if not rows:
        return [f"{THREAT_MODEL}: no threat table with columns {', '.join(need_cols)}"]
    for i, row in enumerate(rows, 1):
        where = f"{THREAT_MODEL} row {i} ({row.get('threat', '?')[:40]})"
        for col in need_cols:
            if not row.get(col):
                errors.append(f"{where}: empty '{col}'")
        refs = re.findall(r"`([^`\s]+)`", row.get("verification", ""))
        ids = re.findall(r"\bCL-T-\d+\b", row.get("verification", ""))
        if not refs and not ids and not row.get("verification", "").lower().startswith("none"):
            errors.append(f"{where}: cite a test (path::name), a check script or a CL-T ID, or start with 'none'")
        for ref in refs:
            if "/" in ref or "::" in ref:
                check_ref(root, where, ref, errors)
        for rid in ids:
            if rid not in reqs:
                errors.append(f"{where}: unknown requirement {rid}")
    threats = [r.get("threat", "").lower() for r in rows]
    for t in required:
        if not any(t.lower() in cell for cell in threats):
            errors.append(f"{THREAT_MODEL}: no row for the Master spec threat '{t}'")
    return errors


# ---------------------------------------------------------------------------------------------
# Evidence resolution


FEATURE_ROW = re.compile(r"^(\|\s*((?:CL-(?:FR|NFR|T)|SD)-\d+)\s*\|.*\|)\s*([^|]*?)\s*\|\s*$")


def status_text(entry: dict[str, Any]) -> str:
    """Status as shown in a feature spec.md: the §16.3 status, plus '(unmeasured)' when flagged."""
    s = str(entry.get("status", ""))
    return f"{s} (unmeasured)" if entry.get("measurement") == "unmeasured" else s


def feature_status_drift(root: Path, trace: dict[str, Any]) -> list[str]:
    out = []
    for spec in sorted((root / "specs").glob("[0-9][0-9][0-9]-*/spec.md")):
        stale = []
        for line in spec.read_text(encoding="utf-8").splitlines():
            m = FEATURE_ROW.match(line)
            if m and isinstance(trace.get(m.group(2)), dict) and m.group(3) != status_text(trace[m.group(2)]):
                stale.append(m.group(2))
        if stale:
            rel = spec.relative_to(root).as_posix()
            out.append(f"{rel}: Status column differs from the RTM for {', '.join(stale)} "
                       f"(run python scripts/spec/sync_feature_status.py {spec.parent.name})")
    return out


def _strip_c_comments(src: str) -> list[str]:
    src = re.sub(r"/\*.*?\*/", lambda m: "\n" * m.group(0).count("\n"), src, flags=re.S)
    return [ln for ln in src.splitlines()]


def has_test(path: Path, name: str) -> bool:
    """True when `path` defines a test called `name` (comments and strings do not count)."""
    src = path.read_text(encoding="utf-8")
    suffix = path.suffix
    if suffix == ".py":
        try:
            tree = ast.parse(src)
        except SyntaxError:
            return False
        return any(
            isinstance(n, ast.FunctionDef | ast.AsyncFunctionDef) and n.name == name and name.startswith("test")
            for n in ast.walk(tree)
        )
    lines = _strip_c_comments(src)
    if suffix == ".rs":
        fn = re.compile(rf"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+{re.escape(name)}\s*[<(]")
        for i, ln in enumerate(lines):
            if ln.lstrip().startswith("//") or not fn.match(ln):
                continue
            # A test attribute (#[test], #[tokio::test(...)]) within the preceding attribute lines.
            j = i - 1
            while j >= 0 and (lines[j].strip().startswith("#[") or lines[j].strip().startswith("//") or not lines[j].strip()):
                if re.match(r"^\s*#\[(?:[\w:]+::)?test\b", lines[j]):
                    return True
                j -= 1
        return False
    if suffix in {".mjs", ".js", ".ts", ".tsx", ".cjs"}:
        call = re.compile(rf"^\s*(?:test|it)\s*\(\s*(['\"`]){re.escape(name)}\1")
        return any(call.match(ln) for ln in lines if not ln.lstrip().startswith("//"))
    return False


def check_ref(root: Path, rid: str, ref: str, errors: list[str]) -> None:
    path, _, name = ref.partition("::")
    p = root / path
    if not p.exists():
        errors.append(f"{rid}: evidence {path} does not exist")
    elif name and (not p.is_file() or not has_test(p, name)):
        errors.append(f"{rid}: {path} defines no test named {name}")


# ---------------------------------------------------------------------------------------------
# Approvals log (maintainer-filled; agents never write rows)


def approvals(root: Path) -> list[dict[str, str]]:
    p = root / APPROVALS
    if not p.exists():
        return []
    rows = []
    header: list[str] | None = None
    for line in p.read_text(encoding="utf-8").splitlines():
        if not line.startswith("|"):
            header = None if not line.strip() else header
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if header is None:
            header = [c.lower() for c in cells]
            continue
        if all(set(c) <= set("-: ") for c in cells):
            continue
        rows.append(dict(zip(header, cells, strict=False)))
    return [r for r in rows if r.get("approver")]


def approved(rows: list[dict[str, str]], artifact: str, revision: str) -> bool:
    return any(r.get("artifact") == artifact and revision and r.get("revision", "").startswith(revision[:12]) for r in rows)


# ---------------------------------------------------------------------------------------------
# The gate


def schema_errors(trace: dict[str, Any]) -> list[str]:
    try:
        import jsonschema  # type: ignore[import-untyped]
    except ImportError:
        return ["jsonschema is required for the RTM schema check (pip install jsonschema==4.26.0, or uv sync)"]
    schema = json.loads(SCHEMA.read_text(encoding="utf-8"))
    validator = jsonschema.Draft202012Validator(schema)
    out = []
    for err in sorted(validator.iter_errors(trace), key=lambda e: [str(p) for p in e.absolute_path]):
        where = "/".join(str(p) for p in err.absolute_path) or "(root)"
        out.append(f"schema: {where}: {err.message}")
    return out


def run(root: Path = ROOT, release: bool = False, today: dt.date | None = None) -> Result:
    res = Result()
    errors, warnings = res.errors, res.warnings
    today = today or dt.date.today()
    try:
        internal = reqgen.internal_dir(root)
    except reqgen.InternalDocsError as exc:
        errors.append(str(exc))
        return res
    spec_text = (internal / SPEC).read_text(encoding="utf-8") if internal else None

    if internal is None:
        res.skipped += [f"{what}: {reqgen.NO_INTERNAL}" for what in INTERNAL_CHECKS]
    elif not reqgen.is_current(root):
        errors.append(f"{REQS} or {MANIFEST} is stale: run python scripts/spec/requirements.py")
    try:
        reqdoc = load_yaml(root / REQS)
        trace = load_yaml(root / TRACE)
    except yaml.YAMLError as exc:
        errors.append(f"invalid YAML: {exc}")
        return res
    reqs: dict[str, Any] = reqdoc["requirements"]
    res.reqs, res.trace = reqs, trace
    if not isinstance(trace, dict):
        errors.append(f"{TRACE} must be a mapping")
        return res

    # Duplicate IDs inside the defining tables (§19 and other reference rows legitimately repeat IDs).
    counts, misplaced = defined_ids(spec_text or "")
    for rid, n in sorted(counts.items()):
        if n > 1:
            errors.append(f"{rid}: defined {n} times in the Master spec")
    for m in misplaced:
        errors.append(f"{m}: requirement row outside its defining section")

    errors.extend(schema_errors(trace))

    rtm = rtm_table(spec_text or "")
    tstages = test_stages(spec_text or "")
    for fr in (r for r in reqs if r.startswith("CL-FR-")):
        if internal and fr not in rtm:
            errors.append(f"{fr}: missing from the §19 RTM table of the Master spec")

    # Staleness (§16.3): the spec changed since the RTM was stamped.
    meta = trace.get("meta") or {}
    spec_sha = reqdoc.get("specSha256", "")
    if meta.get("specSha256") != spec_sha:
        errors.append(
            f"stale evidence: the Master spec changed since the RTM was stamped "
            f"({str(meta.get('specSha256'))[:12]} -> {spec_sha[:12]}); rerun the affected evidence, then run "
            f"python scripts/spec/check.py --stamp"
        )

    log = approvals(root)
    feature_cache: dict[str, str] = {}
    for key in trace:
        if key not in RESERVED_KEYS and not ID_RE.match(str(key)):
            errors.append(f"{key}: unknown top-level key (requirement IDs, meta and protocols only)")
    for rid in reqs:
        if rid not in trace:
            errors.append(f"{rid}: no traceability entry")

    for rid, e in trace.items():
        if rid in RESERVED_KEYS or not ID_RE.match(str(rid)):
            continue
        if rid not in reqs:
            errors.append(f"{rid}: orphan traceability entry (not in the spec)")
            continue
        if not isinstance(e, dict):
            continue
        status = e.get("status")
        if status not in STATUSES:
            errors.append(f"{rid}: status must be one of {list(STATUSES)}")
        if status not in DONE and not e.get("gap"):
            errors.append(f"{rid}: a {status} entry must state its gap")
        if status in DONE and e.get("gap"):
            errors.append(f"{rid}: a {status} entry cannot have an open gap (use implemented)")
        if status == "blocked" and not e.get("blockedBy"):
            errors.append(f"{rid}: a blocked entry must name blockedBy")
        if status == "verified" and e.get("measurement") == "unmeasured":
            errors.append(f"{rid}: an unmeasured target cannot be verified")
        if e.get("measurement") == "measured" and not e.get("runArtifact"):
            errors.append(f"{rid}: a measured target needs its runArtifact")
        if status in {"implemented", "verified", "accepted"} and not e.get("evidence"):
            errors.append(f"{rid}: no evidence")
        # Unapproved changes: `accepted` exists only with a maintainer approval recorded in the log.
        if status == "accepted":
            rev = str(e.get("approvedRevision", ""))
            if not e.get("approvedBy") or not rev:
                errors.append(f"{rid}: accepted without approvedBy/approvedRevision (unapproved change)")
            elif not approved(log, rid, rev):
                errors.append(f"{rid}: accepted but {APPROVALS} records no approval of {rid} at {rev[:12]} (unapproved change)")
            if not e.get("runArtifact"):
                errors.append(f"{rid}: accepted without a runArtifact")
        ra = e.get("runArtifact")
        if isinstance(ra, dict) and ra.get("expires"):
            try:
                if dt.date.fromisoformat(str(ra["expires"])) < today:
                    errors.append(f"{rid}: run artifact expired on {ra['expires']}; rerun the evidence")
            except ValueError:
                errors.append(f"{rid}: runArtifact.expires is not an ISO date")
        # Stage and §19 acceptance tests.
        want = expected_stage(rid, rtm, tstages)
        if want is None:
            if internal:
                errors.append(f"{rid}: no stage can be derived from the Master spec (§15/§19)")
        elif e.get("stage") != want:
            errors.append(f"{rid}: stage must be {want} (Master spec §15/§19), not {e.get('stage')}")
        if rid.startswith("CL-FR-"):
            missing = [t for t in rtm.get(rid, (0, []))[1] if t not in (e.get("tests") or [])]
            if missing:
                errors.append(f"{rid}: tests must list the §19 acceptance tests {missing}")
            for t in e.get("tests") or []:
                if t not in reqs:
                    errors.append(f"{rid}: tests names unknown ID {t}")
                elif status in DONE and (trace.get(t) or {}).get("status") not in DONE:
                    warnings.append(f"{rid}: {status} while its acceptance test {t} is {(trace.get(t) or {}).get('status')}")
        elif e.get("tests"):
            errors.append(f"{rid}: only CL-FR entries list acceptance tests")
        if rid.startswith("CL-T-"):
            want_frs = validated_frs(reqs[rid]["text"])
            if sorted(e.get("validates") or []) != sorted(want_frs):
                errors.append(f"{rid}: validates must be {want_frs} (from the spec text)")
        elif e.get("validates"):
            errors.append(f"{rid}: only CL-T entries list validates")
        # Requirement-level staleness.
        if e.get("textSha256") != text_digest(reqs[rid]["text"]):
            errors.append(f"{rid}: stale evidence: the requirement text changed since the entry was stamped; rerun, then --stamp")
        # Feature folder: every artifact exists and names the requirement.
        feat = str(e.get("feature", ""))
        folder = root / feat
        if not feat or not (folder / "spec.md").exists():
            errors.append(f"{rid}: feature folder {feat} has no spec.md")
        else:
            if feat not in feature_cache:
                feature_cache[feat] = ""
                for art in FEATURE_ARTIFACTS:
                    if not (folder / art).exists():
                        errors.append(f"{feat}: missing feature artifact {art} (spec §16.3, SD-03)")
            if rid not in (folder / "spec.md").read_text(encoding="utf-8"):
                errors.append(f"{rid}: not listed in {feat}/spec.md")
            if (folder / "tasks.md").exists() and rid not in (folder / "tasks.md").read_text(encoding="utf-8"):
                errors.append(f"{rid}: no task in {feat}/tasks.md")
            if (folder / "test-plan.md").exists():
                plan = (folder / "test-plan.md").read_text(encoding="utf-8")
                for t in [rid, *rtm.get(rid, (0, []))[1]]:
                    if t not in plan:
                        errors.append(f"{rid}: {feat}/test-plan.md does not plan {t}")
        for ev in e.get("evidence") or []:
            check_ref(root, rid, str(ev), errors)
        for t in e.get("tasks") or []:
            if not (root / str(t).partition("#")[0]).exists():
                errors.append(f"{rid}: task reference {t} does not exist")

    # Every feature folder is complete, and lists only the requirements the RTM assigns to it.
    for folder in sorted((root / "specs").glob("[0-9][0-9][0-9]-*")):
        feat = f"specs/{folder.name}"
        if feat not in feature_cache:
            for art in FEATURE_ARTIFACTS:
                if not (folder / art).exists():
                    errors.append(f"{feat}: missing feature artifact {art} (spec §16.3, SD-03)")
        spec_md = folder / "spec.md"
        listed = re.findall(r"^\|\s*((?:CL-(?:FR|NFR|T)|SD)-\d+)\s*\|", spec_md.read_text(encoding="utf-8"), flags=re.M) if spec_md.exists() else []
        for rid in listed:
            owner = (trace.get(rid) or {}).get("feature")
            if rid in reqs and owner != feat:
                errors.append(f"{rid}: listed in {feat}/spec.md but the RTM assigns it to {owner}")

    # Public protocol contracts (§19: every public protocol spec is part of the RTM).
    for pid, p in (trace.get("protocols") or {}).items():
        if not isinstance(p, dict):
            continue
        for ref in [p.get("schema", ""), *(p.get("conformance") or [])]:
            if ref:
                check_ref(root, f"protocols.{pid}", str(ref), errors)
        if p.get("status") not in DONE and not p.get("gap"):
            errors.append(f"protocols.{pid}: a {p.get('status')} protocol must state its gap")
        if p.get("status") == "accepted":
            errors.append(f"protocols.{pid}: protocol acceptance is part of the release review, not the RTM gate")

    # SD-03/§16.1: local templates (the Spec Kit substitute) exist for every feature artifact.
    for art in FEATURE_ARTIFACTS if internal else ():
        if not (internal / TEMPLATES / art).exists():
            errors.append(f"{TEMPLATES}/{art}: missing template for a feature artifact (spec §16.1)")

    # §16.3: stateful and security-relevant features describe their state and threat model in plan.md.
    for feat in STATEFUL_FEATURES:
        plan_md = root / feat / "plan.md"
        if not plan_md.exists():
            errors.append(f"{feat}/plan.md: missing; it must describe the state and threat model (spec §16.3)")
        else:
            text = plan_md.read_text(encoding="utf-8")
            headings = {h.strip().lower() for h in re.findall(r"^#+\s*(.+)$", text, flags=re.M)}
            for sec in PLAN_SECTIONS:
                if not any(h.startswith(sec) for h in headings):
                    errors.append(f"{feat}/plan.md: missing a '{sec.capitalize()}' section (spec §16.3)")

    # §11/§17.3: the threat model covers every listed threat and cites only existing tests.
    errors += threat_model_errors(root, spec_text, reqs)

    # The Status column of specs/*/spec.md mirrors the RTM (scripts/spec/sync_feature_status.py).
    warnings += feature_status_drift(root, trace)

    # SD-06: the PR template asks for every required field.
    tpl = root / PR_TEMPLATE
    body = tpl.read_text(encoding="utf-8").lower() if tpl.exists() else ""
    for label, pat in PR_FIELDS.items():
        if not re.search(pat, body, flags=re.M):
            errors.append(f"{PR_TEMPLATE}: missing the SD-06 field '{label}'")

    # SD-01/SD-12: the approved Master and Constitution revisions are recorded by the maintainer. The
    # manifest is generated from the documents, and compared with them above when they are present.
    try:
        manifest = json.loads((root / MANIFEST).read_text(encoding="utf-8"))
        revisions = {a: str(manifest["artifacts"][a]["sha256"]) for a in reqgen.ARTIFACTS}
    except (OSError, ValueError, KeyError, TypeError) as exc:
        errors.append(f"{MANIFEST}: missing or invalid ({type(exc).__name__}: {exc})")
        revisions = {}
    if revisions and revisions["master-spec"] != spec_sha:
        errors.append(f"{MANIFEST}: the master-spec revision differs from specSha256 in {REQS}")
    for artifact, rev in revisions.items():
        if not approved(log, artifact, rev):
            msg = f"{APPROVALS}: no maintainer approval recorded for the current {artifact} revision {rev[:12]} (SD-01, SD-12)"
            (errors if release else warnings).append(msg)

    if release:
        for rid in reqs:
            e = trace.get(rid) or {}
            if e.get("status") != "accepted":
                errors.append(f"release: {rid} is {e.get('status')}, not accepted (SD-09)")
            elif e.get("gap"):
                errors.append(f"release: {rid} still has a gap")
        for pid, p in (trace.get("protocols") or {}).items():
            if p.get("status") not in DONE or p.get("gap"):
                errors.append(f"release: protocol {pid} is {p.get('status')} with gap {p.get('gap')!r}")
    return res


# ---------------------------------------------------------------------------------------------
# Output


def rtm_rows(res: Result) -> list[list[str]]:
    rows = []
    for rid in res.reqs:
        e = res.trace.get(rid) or {}
        ra = e.get("runArtifact") or {}
        rows.append(
            [
                rid,
                str(e.get("stage", "")),
                str(e.get("feature", "")),
                " ".join(e.get("tests") or e.get("validates") or []),
                " ".join(str(x) for x in e.get("evidence") or []),
                str(ra.get("uri", "")),
                str(e.get("status", "")),
                str(e.get("gap", "")),
            ]
        )
    return rows


RTM_HEADER = ["Requirement", "Stage", "Feature", "Acceptance tests / validates", "Evidence", "Run artifact", "Status", "Gap"]


def render_rtm(res: Result, fmt: str) -> str:
    rows = rtm_rows(res)
    if fmt == "csv":
        buf = io.StringIO()
        w = csv.writer(buf, lineterminator="\n")
        w.writerow(RTM_HEADER)
        w.writerows(rows)
        return buf.getvalue()
    out = ["| " + " | ".join(RTM_HEADER) + " |", "|" + "---|" * len(RTM_HEADER)]
    for r in rows:
        out.append("| " + " | ".join(c.replace("|", "\\|") for c in r) + " |")
    return "\n".join(out) + "\n"


def stamp(root: Path) -> int:
    """Record current digests. Run only after the affected evidence was rerun (CI green)."""
    reqdoc = load_yaml(root / REQS)
    reqs = reqdoc["requirements"]
    path = root / TRACE
    lines = path.read_text(encoding="utf-8").splitlines()
    current = None
    out = []
    for ln in lines:
        m = re.match(r"^([A-Za-z][\w-]*):", ln)
        if m:
            current = m.group(1)
        if current == "meta" and re.match(r"^  specSha256:", ln):
            ln = f"  specSha256: {reqdoc['specSha256']}"
        elif current in reqs and re.match(r"^  textSha256:", ln):
            ln = f"  textSha256: {text_digest(reqs[current]['text'])}"
        out.append(ln)
    path.write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")
    print("stamped", TRACE)
    return 0


def main(argv: list[str]) -> int:
    root = ROOT
    if "--root" in argv:
        root = Path(argv[argv.index("--root") + 1]).resolve()
    if "--stamp" in argv:
        return stamp(root)
    release = "--release" in argv
    res = run(root, release=release)
    if "--rtm" in argv:
        i = argv.index("--rtm")
        fmt = argv[i + 1] if i + 1 < len(argv) and not argv[i + 1].startswith("--") else "md"
        sys.stdout.write(render_rtm(res, fmt))
        return 1 if res.errors else 0
    for line in res.errors:
        print("ERROR", line)
    for line in res.warnings:
        print("WARN ", line)
    for line in res.skipped:
        print("SKIPPED", line)
    c = Counter((res.trace.get(r) or {}).get("status") for r in res.reqs)
    print(f"{len(res.reqs)} requirements; " + ", ".join(f"{k} {v}" for k, v in sorted(c.items(), key=lambda kv: str(kv[0]))))
    if "--report" in argv:
        for rid in res.reqs:
            e = res.trace.get(rid) or {}
            if e.get("gap"):
                print(f"  {rid} [{e.get('status')}] {e['gap']}")
        for pid, p in (res.trace.get("protocols") or {}).items():
            if p.get("gap"):
                print(f"  protocols.{pid} [{p.get('status')}] {p['gap']}")
    if release:
        print("release gate:", "FAILED" if res.errors else "passed", "(expected to fail until the maintainer accepts every entry)")
    return 1 if res.errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
