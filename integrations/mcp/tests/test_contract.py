"""SD-04 / CL-FR-33 / CL-T-30: the MCP tool surface equals the reviewed snapshot in
schemas/mcp/tools.v1.json, its schemas are valid, and the tool set is the specified one."""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator

_spec = importlib.util.spec_from_file_location("gen_mcp_tools", Path(__file__).resolve().parents[3] / "scripts/gen-mcp-tools.py")
assert _spec is not None and _spec.loader is not None
contract = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(contract)

SNAPSHOT = json.loads(contract.SNAPSHOT.read_text(encoding="utf-8"))
TOOLS = {t["name"]: t for t in SNAPSHOT["tools"]}
# Spec §9.
SPECIFIED = {
    "inspect_schema",
    "suggest_mapping",
    "validate_mapping",
    "generate_obligations",
    "verify_mapping",
    "get_counterexamples",
    "get_proof_scope",
    "compile_adapter",
    "check_drift",
    "compose_contracts",
    "export_contract_bundle",
    "cancel_job",
}


def test_the_tool_surface_matches_the_reviewed_snapshot() -> None:
    assert contract.render() == contract.SNAPSHOT.read_text(encoding="utf-8"), (
        "the MCP tool surface changed: run `just contracts` and review the diff of schemas/mcp/tools.v1.json"
    )


def test_an_unreviewed_change_is_reported(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    changed = json.loads(json.dumps(SNAPSHOT))
    changed["tools"][0]["annotations"]["readOnlyHint"] = not changed["tools"][0]["annotations"]["readOnlyHint"]
    stale = tmp_path / "tools.json"
    stale.write_text(json.dumps(changed, indent=2, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8")
    monkeypatch.setattr(contract, "SNAPSHOT", stale)
    assert contract.main(["--check"]) == 1
    assert contract.main([]) == 0
    assert contract.main(["--check"]) == 0


def test_the_snapshot_has_the_specified_tools_with_valid_schemas() -> None:
    assert SPECIFIED <= set(TOOLS)
    for name, t in TOOLS.items():
        Draft202012Validator.check_schema(t["inputSchema"])
        Draft202012Validator.check_schema(t["outputSchema"])
        hints = t["annotations"]
        assert {"readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"} <= set(hints), name
        # No tool deletes or writes outside ContractLens (spec §17.2).
        assert hints["destructiveHint"] is False, name
        assert t["description"], name
    assert len(SNAPSHOT["resourceTemplates"]) == 2
