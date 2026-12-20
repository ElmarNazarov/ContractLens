"""Tests for the SDD gate (scripts/spec/check.py): one failing fixture per detection class plus a passing
tree (SD-07). Run: pytest scripts/spec/test_check.py"""

from __future__ import annotations

import datetime as dt
import hashlib
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check  # noqa: E402
import requirements as reqgen  # noqa: E402

SPEC = """\
# Fixture spec

## 4. Functional requirements

| ID | Requirement | Acceptance criterion |
|---|---|---|
| CL-FR-01 | Projects | cross-project deny |
| CL-FR-02 | Catalog | hash schemas |

## 5. NFR targets

| ID | Target / gate |
|---|---|
| CL-NFR-01 | verify max 60s |

## 12. Testing and benchmark

| ID | Test and exact acceptance |
|---|---|
| CL-T-01 | project isolation (FR01) |
| CL-T-02 | remote ref denied (FR02) |

## 15. Roadmap

| Stage | Dependencies | Deliverables | Exit gate |
|---|---:|---|---|
| 1 Repo / CI / SDD | 0 | workspace | SD initial |
| 2 Project + artifacts | 1 | metadata | IDOR tests (FR01/02, T01/02) |

## 16. SDD

### 16.4. SD / CI

- Gate SD-01: Master revision and Constitution before implementation.

## 19. RTM

| Requirement ID | Primary implementation stage | Required acceptance tests |
|---|---:|---|
| CL-FR-01 | 2 | CL-T-01 |
| CL-FR-02 | 2 | CL-T-02 |
"""

PR = """\
- Requirement IDs:
- Spec link:
- Tasks:
## Tests
## Contract diff
## Security impact
## Measured evidence
"""

FEATURE = "specs/001-core"
IDS = ["CL-FR-01", "CL-FR-02", "CL-NFR-01", "CL-T-01", "CL-T-02", "SD-01"]


def digest(root: Path, rid: str) -> str:
    reqs = check.load_yaml(root / check.REQS)["requirements"]
    return check.text_digest(reqs[rid]["text"])


def entry(root: Path, rid: str, **extra: str) -> str:
    stage = {"CL-FR": 2, "CL-NFR": 20, "CL-T": 2, "SD": 1}[rid.rsplit("-", 1)[0]]
    lines = [f"{rid}:", f"  feature: {FEATURE}", f"  stage: {stage}"]
    if rid.startswith("CL-FR-"):
        lines.append(f"  tests: [CL-T-{rid[-2:]}]")
    if rid.startswith("CL-T-"):
        lines.append(f"  validates: [CL-FR-{rid[-2:]}]")
    lines += [
        f"  status: {extra.pop('status', 'verified')}",
        f"  evidence: [{extra.pop('evidence', 'tests/a.rs::t_one, tests/test_b.py::test_two, tests/c.test.mjs::three')}]",
    ]
    lines += [f"  {k}: {v}" for k, v in extra.items()]
    lines.append(f"  textSha256: {digest(root, rid)}")
    return "\n".join(lines)


def write_trace(root: Path, overrides: dict[str, dict[str, str]] | None = None, tail: str = "") -> None:
    overrides = overrides or {}
    sha = check.load_yaml(root / check.REQS)["specSha256"]
    body = [f"meta:\n  spec: {check.SPEC}\n  specSha256: {sha}"]
    body += [entry(root, rid, **dict(overrides.get(rid, {}))) for rid in IDS]
    (root / check.TRACE).write_text("\n".join(body) + "\n" + tail, encoding="utf-8")


@pytest.fixture
def tree(tmp_path: Path) -> Path:
    root = tmp_path
    (root / "docs/specifications").mkdir(parents=True)
    (root / check.SPEC).write_text(SPEC, encoding="utf-8")
    (root / check.REQS).write_text(reqgen.build(root), encoding="utf-8")
    (root / ".specify/memory").mkdir(parents=True)
    (root / check.CONSTITUTION).write_text("# Constitution\n", encoding="utf-8")
    (root / ".github").mkdir()
    (root / check.PR_TEMPLATE).write_text(PR, encoding="utf-8")
    (root / check.TEMPLATES).mkdir(parents=True)
    for art in check.FEATURE_ARTIFACTS:
        (root / check.TEMPLATES / art).write_text(f"# {art}\n", encoding="utf-8")
    feat = root / FEATURE
    feat.mkdir(parents=True)
    table = "| ID | Requirement | Status |\n|---|---|---|\n" + "".join(f"| {r} | x | x |\n" for r in IDS)
    for art in check.FEATURE_ARTIFACTS:
        (feat / art).write_text(f"# {art}\n\n{table}", encoding="utf-8")
    (root / "tests").mkdir()
    (root / "tests/a.rs").write_text(
        "// fn t_comment() {}\n/* fn t_block() {} */\n#[test]\nfn t_one() {}\n\nfn helper() {}\n", encoding="utf-8"
    )
    (root / "tests/test_b.py").write_text('def test_two():\n    pass\n\n\ndef helper():\n    "def test_doc(): no"\n', encoding="utf-8")
    (root / "tests/c.test.mjs").write_text('test("three", () => {});\n// test("four", () => {});\n', encoding="utf-8")
    for stateful in check.STATEFUL_FEATURES:
        (root / stateful).mkdir(parents=True, exist_ok=True)
        for art in check.FEATURE_ARTIFACTS:
            (root / stateful / art).write_text(f"# {art}\n", encoding="utf-8")
        (root / stateful / "plan.md").write_text("# Plan\n\n## State model\n\nx\n\n## Threat model\n\ny\n", encoding="utf-8")
    write_trace(root)
    return root


def errs(root: Path, **kw: object) -> list[str]:
    return check.run(root, **kw).errors  # type: ignore[arg-type]


def has(errors: list[str], needle: str) -> bool:
    return any(needle in e for e in errors)


def test_passing_tree(tree: Path) -> None:
    res = check.run(tree)
    assert res.errors == []
    assert any("no maintainer approval" in w for w in res.warnings)  # SD-01: drafts are reported, not errors


def test_duplicate_yaml_keys_are_rejected(tree: Path) -> None:
    write_trace(tree, tail=entry(tree, "SD-01") + "\n")
    assert has(errs(tree), "duplicate key 'SD-01'")


def test_schema_violation(tree: Path) -> None:
    write_trace(tree, {"CL-FR-01": {"colour": "blue"}})
    assert has(errs(tree), "schema: CL-FR-01: Additional properties are not allowed")


def test_unknown_status_is_rejected(tree: Path) -> None:
    write_trace(tree, {"CL-FR-01": {"status": "covered"}})
    assert has(errs(tree), "CL-FR-01: status must be one of")


def test_unmapped_and_orphan_ids(tree: Path) -> None:
    write_trace(tree, tail=entry(tree, "SD-01").replace("SD-01:", "SD-09:", 1) + "\n")
    text = (tree / check.TRACE).read_text(encoding="utf-8").replace("CL-NFR-01:", "CL-NFR-99:", 1)
    (tree / check.TRACE).write_text(text, encoding="utf-8")
    e = errs(tree)
    assert has(e, "CL-NFR-01: no traceability entry")
    assert has(e, "CL-NFR-99: orphan traceability entry")
    assert has(e, "SD-09: orphan traceability entry")


def test_duplicate_ids_in_defining_tables(tree: Path) -> None:
    spec = SPEC.replace("| CL-FR-02 | Catalog | hash schemas |", "| CL-FR-02 | Catalog | hash schemas |\n| CL-FR-01 | Again | twice |")
    (tree / check.SPEC).write_text(spec, encoding="utf-8")
    (tree / check.REQS).write_text(reqgen.build(tree), encoding="utf-8")
    assert has(errs(tree), "CL-FR-01: defined 2 times")


def test_rtm_reference_rows_may_repeat_ids(tree: Path) -> None:
    counts, misplaced = check.defined_ids(SPEC)
    assert counts["CL-FR-01"] == 1 and misplaced == []


def test_missing_feature_artifact(tree: Path) -> None:
    (tree / FEATURE / "analyze.md").unlink()
    assert has(errs(tree), "missing feature artifact analyze.md")


def test_missing_local_template(tree: Path) -> None:
    (tree / check.TEMPLATES / "checklist.md").unlink()
    assert has(errs(tree), ".specify/templates/checklist.md: missing template")


def test_requirement_missing_from_feature_spec_tasks_and_test_plan(tree: Path) -> None:
    for art in ("spec.md", "tasks.md", "test-plan.md"):
        p = tree / FEATURE / art
        p.write_text(p.read_text(encoding="utf-8").replace("| CL-NFR-01 | x | x |\n", ""), encoding="utf-8")
    e = errs(tree)
    assert has(e, "CL-NFR-01: not listed in specs/001-core/spec.md")
    assert has(e, "CL-NFR-01: no task in specs/001-core/tasks.md")
    assert has(e, "CL-NFR-01: specs/001-core/test-plan.md does not plan CL-NFR-01")


def test_fr_must_list_the_section_19_tests(tree: Path) -> None:
    text = (tree / check.TRACE).read_text(encoding="utf-8").replace("  tests: [CL-T-01]\n", "  tests: []\n", 1)
    (tree / check.TRACE).write_text(text, encoding="utf-8")
    assert has(errs(tree), "CL-FR-01: tests must list the §19 acceptance tests ['CL-T-01']")


def test_stage_must_match_the_spec(tree: Path) -> None:
    text = (tree / check.TRACE).read_text(encoding="utf-8").replace("CL-FR-02:\n  feature: specs/001-core\n  stage: 2", "CL-FR-02:\n  feature: specs/001-core\n  stage: 7")
    (tree / check.TRACE).write_text(text, encoding="utf-8")
    assert has(errs(tree), "CL-FR-02: stage must be 2")


def test_validates_must_match_the_test_text(tree: Path) -> None:
    text = (tree / check.TRACE).read_text(encoding="utf-8").replace("  validates: [CL-FR-02]", "  validates: [CL-FR-01]")
    (tree / check.TRACE).write_text(text, encoding="utf-8")
    assert has(errs(tree), "CL-T-02: validates must be ['CL-FR-02']")


def test_spec_change_makes_evidence_stale(tree: Path) -> None:
    (tree / check.SPEC).write_text(SPEC.replace("cross-project deny", "cross-project deny and revoke"), encoding="utf-8")
    (tree / check.REQS).write_text(reqgen.build(tree), encoding="utf-8")
    e = errs(tree)
    assert has(e, "stale evidence: the Master spec changed")
    assert has(e, "CL-FR-01: stale evidence: the requirement text changed")
    assert not has(e, "CL-FR-02: stale")
    assert check.stamp(tree) == 0
    assert errs(tree) == []


def test_stale_requirements_yaml(tree: Path) -> None:
    (tree / check.SPEC).write_text(SPEC + "\n", encoding="utf-8")
    assert has(errs(tree), "requirements.yaml is stale")


def test_missing_evidence_path_and_test_names(tree: Path) -> None:
    ev = "tests/nope.rs, tests/a.rs::t_comment, tests/a.rs::t_block, tests/a.rs::helper, tests/test_b.py::test_doc, tests/c.test.mjs::four"
    write_trace(tree, {"CL-FR-01": {"evidence": ev}})
    e = errs(tree)
    assert has(e, "evidence tests/nope.rs does not exist")
    for name in ("t_comment", "t_block", "helper", "test_doc", "four"):
        assert has(e, f"defines no test named {name}"), name


def test_open_gap_rules(tree: Path) -> None:
    write_trace(tree, {"CL-FR-01": {"status": "implemented"}, "CL-FR-02": {"gap": '"x"'}, "SD-01": {"status": "blocked", "gap": '"owner"'}})
    e = errs(tree)
    assert has(e, "CL-FR-01: a implemented entry must state its gap")
    assert has(e, "CL-FR-02: a verified entry cannot have an open gap")
    assert has(e, "SD-01: a blocked entry must name blockedBy")


def test_unmeasured_target_cannot_be_verified(tree: Path) -> None:
    write_trace(tree, {"CL-NFR-01": {"measurement": "unmeasured"}})
    assert has(errs(tree), "CL-NFR-01: an unmeasured target cannot be verified")


def test_accepted_without_recorded_approval_is_an_unapproved_change(tree: Path) -> None:
    ra = '{uri: "ci://run/1", sha256: "' + "a" * 64 + '", expires: "2999-01-01"}'
    write_trace(tree, {"CL-FR-01": {"status": "accepted"}, "CL-FR-02": {"status": "accepted", "approvedBy": "maintainer", "approvedRevision": "0123456789ab", "runArtifact": ra}})
    e = errs(tree)
    assert has(e, "CL-FR-01: accepted without approvedBy/approvedRevision (unapproved change)")
    assert has(e, "CL-FR-01: accepted without a runArtifact")
    assert has(e, "CL-FR-02: accepted but docs/specifications/approvals.md records no approval")
    (tree / check.APPROVALS).write_text(
        "| Date | Artifact | Revision | Approver | Notes |\n|---|---|---|---|---|\n| 2026-12-20 | CL-FR-02 | 0123456789abcdef | maintainer | |\n",
        encoding="utf-8",
    )
    e = errs(tree)
    assert not has(e, "CL-FR-02:")


def test_expired_run_artifact(tree: Path) -> None:
    ra = '{uri: "ci://run/1", sha256: "' + "b" * 64 + '", expires: "2026-01-01"}'
    write_trace(tree, {"CL-FR-01": {"runArtifact": ra}})
    assert has(check.run(tree, today=dt.date(2026, 12, 20)).errors, "CL-FR-01: run artifact expired on 2026-01-01")


def test_pr_template_must_carry_sd06_fields(tree: Path) -> None:
    (tree / check.PR_TEMPLATE).write_text(PR.replace("- Tasks:\n", "").replace("- Spec link:\n", ""), encoding="utf-8")
    e = errs(tree)
    assert has(e, "missing the SD-06 field 'tasks'") and has(e, "missing the SD-06 field 'spec link'")


def test_protocol_entries_are_checked(tree: Path) -> None:
    tail = "protocols:\n  api:\n    feature: specs/001-core\n    version: v1\n    schema: schemas/missing.json\n    conformance: [tests/a.rs::t_one]\n    status: implemented\n"
    write_trace(tree, tail=tail)
    e = errs(tree)
    assert has(e, "protocols.api: evidence schemas/missing.json does not exist")
    assert has(e, "protocols.api: a implemented protocol must state its gap")


def test_unknown_top_level_key(tree: Path) -> None:
    write_trace(tree, tail="extras: {}\n")
    assert has(errs(tree), "extras: unknown top-level key")


def test_release_mode_fails_until_everything_is_accepted(tree: Path) -> None:
    e = errs(tree, release=True)
    assert has(e, "release: CL-FR-01 is verified, not accepted")
    assert has(e, "no maintainer approval recorded for the current master-spec revision")


def test_release_mode_passes_on_an_all_accepted_tree(tree: Path) -> None:
    ra = '{uri: "ci://run/7", sha256: "' + "c" * 64 + '", expires: "2999-01-01"}'
    rev = "0123456789abcdef"
    write_trace(tree, {rid: {"status": "accepted", "approvedBy": "maintainer", "approvedRevision": rev, "runArtifact": ra} for rid in IDS})
    spec_sha = check.load_yaml(tree / check.REQS)["specSha256"]
    const_sha = hashlib.sha256((tree / check.CONSTITUTION).read_bytes()).hexdigest()
    rows = [f"| 2026-12-20 | {rid} | {rev} | maintainer | |" for rid in IDS]
    rows += [f"| 2026-12-20 | master-spec | {spec_sha} | maintainer | |", f"| 2026-12-20 | constitution | {const_sha} | maintainer | |"]
    (tree / check.APPROVALS).write_text("| Date | Artifact | Revision | Approver | Notes |\n|---|---|---|---|---|\n" + "\n".join(rows) + "\n", encoding="utf-8")
    assert errs(tree, release=True) == []


def test_rtm_table_output(tree: Path) -> None:
    res = check.run(tree)
    md = check.render_rtm(res, "md").splitlines()
    assert md[0].startswith("| Requirement | Stage | Feature |")
    assert md[2].startswith("| CL-FR-01 | 2 | specs/001-core | CL-T-01 | tests/a.rs::t_one")
    csv_out = check.render_rtm(res, "csv").splitlines()
    assert csv_out[1].startswith("CL-FR-01,2,specs/001-core,CL-T-01,")
    assert len(csv_out) == len(IDS) + 1


def test_cli_exit_codes(tree: Path) -> None:
    script = Path(check.__file__)
    ok = subprocess.run([sys.executable, str(script), "--root", str(tree)], capture_output=True, text=True)
    assert ok.returncode == 0, ok.stdout
    rel = subprocess.run([sys.executable, str(script), "--root", str(tree), "--release"], capture_output=True, text=True)
    assert rel.returncode == 1 and "release gate: FAILED" in rel.stdout


THREAT_SPEC = """
## 11. Security-specific controls and failure modes

| Threat/failure | Mitigation |
|---|---|
| External $ref SSRF or data leak | offline parse |
| Schema bomb recursive/huge | limits |

## 17. Operations

### 17.3. Security, storage and operation

Threat model includes untrusted inputs (schema, plugin), IDOR and denial of service. Threat matrix: asset.
"""

THREAT_MODEL = """\
| Threat | Asset | Attacker assumption | Entry | Mitigation | Verification | Residual risk |
|---|---|---|---|---|---|---|
| External $ref SSRF or data leak | net | author | import | offline | `tests/a.rs::t_one` | none known |
| Schema bomb recursive/huge | cpu | author | import | limits | `tests/test_b.py::test_two`, CL-T-02 | large inputs |
| Untrusted input: schema | cpu | author | import | limits | `tests/c.test.mjs::three` | none known |
| Untrusted input: plugin | host | author | plugin | sandbox | `tests/a.rs` | none known |
| IDOR | data | member | api | scoping | CL-T-01 | none known |
| Denial of service | cpu | anyone | api | quotas | none: no load test yet | latency unmeasured |
"""


def with_threats(root: Path, model: str | None) -> None:
    (root / check.SPEC).write_text(SPEC + THREAT_SPEC, encoding="utf-8")
    (root / check.REQS).write_text(reqgen.build(root), encoding="utf-8")
    write_trace(root)
    if model is not None:
        (root / check.THREAT_MODEL).write_text(model, encoding="utf-8")


def test_spec_threats_parse_section_11_and_17_3() -> None:
    assert check.spec_threats(SPEC + THREAT_SPEC) == [
        "External $ref SSRF or data leak",
        "Schema bomb recursive/huge",
        "untrusted input: schema",
        "untrusted input: plugin",
        "IDOR",
        "denial of service",
    ]


def test_threat_model_covering_every_threat_passes(tree: Path) -> None:
    with_threats(tree, THREAT_MODEL)
    assert errs(tree) == []


def test_threat_model_is_required_when_the_spec_lists_threats(tree: Path) -> None:
    with_threats(tree, None)
    assert has(errs(tree), "docs/threat-model.md: missing")


def test_threat_model_missing_row_unknown_test_and_empty_risk(tree: Path) -> None:
    bad = (
        THREAT_MODEL.replace("| IDOR | data | member | api | scoping | CL-T-01 | none known |\n", "")
        .replace("`tests/a.rs::t_one`", "`tests/a.rs::t_gone`")
        .replace("| large inputs |", "| |")
        .replace("`tests/a.rs` |", "`tests/missing.rs` |")
        .replace("| none: no load test yet |", "| CL-T-99 |")
    )
    with_threats(tree, bad)
    errors = errs(tree)
    assert has(errors, "no row for the Master spec threat 'IDOR'")
    assert has(errors, "defines no test named t_gone")
    assert has(errors, "empty 'residual risk'")
    assert has(errors, "evidence tests/missing.rs does not exist")
    assert has(errors, "unknown requirement CL-T-99")


def test_stateful_feature_plans_need_state_and_threat_models(tree: Path) -> None:
    feat = tree / check.STATEFUL_FEATURES[0]
    (feat / "plan.md").write_text("# Plan\n\n## State model\n\nqueued -> running\n", encoding="utf-8")
    errors = errs(tree)
    assert has(errors, f"{check.STATEFUL_FEATURES[0]}/plan.md: missing a 'Threat model' section")
    assert not has(errors, "missing a 'State model' section")
    (feat / "plan.md").write_text("# Plan\n\n## State model\n\nx\n\n## Threat model\n\ny\n", encoding="utf-8")
    assert not has(errs(tree), "plan.md: missing")


def test_sync_feature_status_rewrites_status_and_gaps() -> None:
    import sync_feature_status as sync

    trace = {
        "CL-FR-01": {"status": "verified"},
        "CL-NFR-01": {"status": "implemented", "measurement": "unmeasured", "gap": "not measured"},
    }
    old = (
        "# x\n\n| ID | Requirement | Status |\n|---|---|---|\n| CL-FR-01 | a | covered |\n| CL-NFR-01 | b | unmeasured |\n\n"
        "## Known gaps\n\n- CL-NFR-01: stale text\n\nNon-goals are in decisions.md.\n"
    )
    new = sync.render(old, trace)
    assert "| CL-FR-01 | a | verified |" in new
    assert "| CL-NFR-01 | b | implemented (unmeasured) |" in new
    assert "- CL-NFR-01: not measured" in new and "stale text" not in new
    assert new.endswith("Non-goals are in decisions.md.\n")
    assert sync.render(new, trace) == new


def test_missing_stateful_plan_and_status_drift_are_reported(tree: Path) -> None:
    (tree / check.STATEFUL_FEATURES[0] / "plan.md").unlink()
    assert has(errs(tree), f"{check.STATEFUL_FEATURES[0]}/plan.md: missing")
    feat = tree / "specs" / "001-x"
    feat.mkdir(parents=True, exist_ok=True)
    rid = IDS[0]
    (feat / "spec.md").write_text(f"| ID | R | Status |\n|---|---|---|\n| {rid} | r | covered |\n", encoding="utf-8")
    warnings = check.run(tree).warnings
    assert any("specs/001-x/spec.md: Status column differs from the RTM" in w and rid in w for w in warnings)


def test_feature_status_sync_is_idempotent() -> None:
    import sync_feature_status as sync

    text = "# Spec\n\n## Known gaps\n\nNone recorded in the RTM.\n\nNone recorded.\n\nNon-goals are in `decisions.md`.\n"
    once = sync.render(text, {})
    assert once.count("None recorded") == 1
    assert "Non-goals are in `decisions.md`." in once
    assert sync.render(once, {}) == once
