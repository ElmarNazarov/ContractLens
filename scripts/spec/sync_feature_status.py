"""Keep the Status column and the "Known gaps" list of specs/*/spec.md in step with traceability.yaml.

  python scripts/spec/sync_feature_status.py --check [FOLDER...]   exit 1 and list folders that differ
  python scripts/spec/sync_feature_status.py [FOLDER...]           rewrite them (default: every folder)

The RTM is the source of truth (§16.3 statuses; `measurement: unmeasured` is shown next to the status).
Only the requirement table's Status cells and the bullets under "## Known gaps" are rewritten.
"""

from __future__ import annotations

import sys
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check  # noqa: E402

ROW = check.FEATURE_ROW
status_text = check.status_text


def render(text: str, trace: dict[str, Any]) -> str:
    out: list[str] = []
    ids: list[str] = []
    lines = text.splitlines()
    i = 0
    while i < len(lines):
        line = lines[i]
        m = ROW.match(line)
        if m and m.group(2) in trace:
            ids.append(m.group(2))
            line = f"{m.group(1)} {status_text(trace[m.group(2)])} |"
        if line.strip().lower() == "## known gaps":
            out.append(line)
            out.append("")
            gaps = [f"- {rid}: {trace[rid]['gap']}" for rid in ids if trace[rid].get("gap")]
            out.extend(gaps or ["None recorded in the RTM."])
            i += 1
            # Drop the old bullets and the "None recorded" placeholder; keep hand-written prose after them.
            while i < len(lines) and not lines[i].startswith("#"):
                prose = lines[i].strip() and not lines[i].startswith(("- ", "None recorded")) and lines[i - 1].strip() == ""
                if prose:
                    break
                i += 1
            out.append("")
            continue
        out.append(line)
        i += 1
    return "\n".join(out).rstrip("\n") + "\n"


def main(argv: list[str]) -> int:
    check_only = "--check" in argv
    names = [a for a in argv if not a.startswith("--")]
    trace = check.load_yaml(check.ROOT / check.TRACE)
    folders = [check.ROOT / "specs" / n for n in names] or sorted((check.ROOT / "specs").glob("[0-9][0-9][0-9]-*"))
    differ = []
    for folder in folders:
        spec = folder / "spec.md"
        old = spec.read_text(encoding="utf-8")
        new = render(old, trace)
        if new != old:
            differ.append(folder.name)
            if not check_only:
                spec.write_text(new, encoding="utf-8", newline="\n")
    for name in differ:
        print(("differs: " if check_only else "updated: ") + f"specs/{name}/spec.md")
    return 1 if check_only and differ else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
