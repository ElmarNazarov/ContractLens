import { describe, expect, test } from "vitest";
import { checkState, lintRanges, offsetOf, sortDiagnostics } from "../../lib/diagnostics";

const text = "apiVersion: contractlens.io/v1\nname: x\nmapping:\n  order_ref: {op: fild, path: order_id}\n";

describe("positions", () => {
  test("a 1-based line and column map to the editor offset", () => {
    const off = offsetOf(text, 4, 19);
    expect(text.slice(off, off + 4)).toBe("fild");
  });

  test("columns count code points, not UTF-16 units", () => {
    const t = "a: \u{1F600}x\n";
    expect(t.slice(offsetOf(t, 1, 5), offsetOf(t, 1, 5) + 1)).toBe("x");
  });

  test("positions past the end are clamped", () => {
    expect(offsetOf(text, 99, 1)).toBe(text.length);
    expect(offsetOf("ab\ncd", 1, 99)).toBe(2);
  });

  test("lint ranges cover the token at the span and skip diagnostics without one", () => {
    const r = lintRanges(text, [
      { code: "DSL_UNKNOWN_OP", message: "unknown variant", severity: "error", span: { line: 4, col: 19 } },
      { code: "TYPE_UNKNOWN_FIELD", message: "no span", severity: "error", path: "/mapping/x" },
    ]);
    expect(r).toHaveLength(1);
    expect(text.slice(r[0].from, r[0].to)).toBe("fild");
    expect(r[0].severity).toBe("error");
  });
});

describe("severity", () => {
  const warn = { code: "SCHEMA_OPAQUE", message: "unsupported source construct retained", severity: "warning" };
  const err = { code: "TYPE_UNKNOWN_FIELD", message: "unknown field", severity: "error", span: { line: 2, col: 1 } };
  const info = { code: "X", message: "y", severity: "info" };

  test("warnings are never a plain pass", () => {
    expect(checkState([])).toBe("ok");
    expect(checkState([warn])).toBe("notes");
    expect(checkState([info])).toBe("notes");
    expect(checkState([warn, err])).toBe("errors");
  });

  test("errors come first, then warnings, then infos", () => {
    expect(sortDiagnostics([info, warn, err]).map((d) => d.severity)).toEqual(["error", "warning", "info"]);
  });

  test("a diagnostic without a severity counts as an error", () => {
    expect(checkState([{ code: "Z", message: "m" }])).toBe("errors");
  });
});
