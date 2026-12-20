"""Regenerate schemas/mcp/tools.v1.json, the published contract of the MCP server: every tool with its description, input and output
schema and annotations, and the resource templates (CL-FR-33, SD-04).

The committed file is the reviewed snapshot; integrations/mcp/tests/test_contract.py compares it
with the running server, so a change of the tool surface is always a visible diff.

    uv run --frozen python scripts/gen-mcp-tools.py          # rewrite the snapshot
    uv run --frozen python scripts/gen-mcp-tools.py --check  # exit 1 if it is out of date
"""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path
from typing import Any

from mcp import Client

from contractlens_mcp.server import Api, build

SNAPSHOT = Path(__file__).resolve().parents[1] / "schemas/mcp/tools.v1.json"


def _plain(model: Any) -> dict[str, Any]:
    out: dict[str, Any] = model.model_dump(mode="json", by_alias=True, exclude_none=True)
    return out


async def _surface() -> dict[str, Any]:
    async with Client(build(Api("http://localhost"))) as client:
        tools = [_plain(t) for t in (await client.list_tools()).tools]
        resources = [_plain(r) for r in (await client.list_resource_templates()).resource_templates]
    return {
        "description": "Tools and resource templates of the ContractLens MCP server v1",
        "tools": sorted(tools, key=lambda t: str(t["name"])),
        "resourceTemplates": sorted(resources, key=lambda r: str(r["uriTemplate"])),
    }


def render() -> str:
    """The surface of the running server as the snapshot's text (no API call is made)."""
    return json.dumps(asyncio.run(_surface()), indent=2, sort_keys=True, ensure_ascii=False) + "\n"


def main(argv: list[str]) -> int:
    text = render()
    if "--check" in argv:
        if not SNAPSHOT.is_file() or SNAPSHOT.read_text(encoding="utf-8") != text:
            print("schemas/mcp/tools.v1.json is out of date: run `just contracts` and review the diff", file=sys.stderr)
            return 1
        print("schemas/mcp/tools.v1.json is up to date")
        return 0
    SNAPSHOT.parent.mkdir(parents=True, exist_ok=True)
    SNAPSHOT.write_text(text, encoding="utf-8", newline="\n")
    print("schemas/mcp/tools.v1.json written")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
