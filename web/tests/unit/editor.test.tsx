// The CodeMirror mapping editor: an accessible text box whose document follows the `value`
// prop without reporting it as a user edit, and which jumps to a diagnostic location.
import { render, screen } from "@testing-library/react";
import { createRef } from "react";
import { beforeAll, describe, expect, test, vi } from "vitest";
import { EditorView } from "@codemirror/view";
import { CodeEditor, type CodeEditorHandle } from "@/app/components/CodeEditor";

beforeAll(() => {
  // jsdom has no layout; CodeMirror measures text ranges.
  const rects = () => Object.assign([], { item: () => null }) as unknown as DOMRectList;
  Range.prototype.getClientRects = rects;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
});

describe("CodeEditor", () => {
  test("is a labelled text box and loads a new value without calling onChange", () => {
    const onChange = vi.fn();
    const { rerender } = render(<CodeEditor value={"a: 1\n"} onChange={onChange} label="Mapping (YAML)" describedBy="help" />);
    const box = screen.getByRole("textbox", { name: "Mapping (YAML)" });
    expect(box.getAttribute("aria-describedby")).toBe("help");
    expect(box.textContent).toContain("a: 1");
    rerender(<CodeEditor value={"b: 2\n"} onChange={onChange} label="Mapping (YAML)" describedBy="help" />);
    expect(screen.getByRole("textbox").textContent).toContain("b: 2");
    expect(onChange).not.toHaveBeenCalled();
  });

  test("focusAt moves the cursor to a line and column (code points)", () => {
    const ref = createRef<CodeEditorHandle>();
    render(<CodeEditor ref={ref} value={"name: x\nmapping:\n  é😀: {op: nope}\n"} onChange={() => {}} label="m" />);
    ref.current!.focusAt(3, 5);
    const view = EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement)!;
    // Line 3 starts at UTF-16 offset 17; column 5 counts "  é😀" as four code points.
    expect(view.state.selection.main.head).toBe(17 + 2 + 1 + 2);
    expect(view.state.sliceDoc(view.state.selection.main.head, view.state.selection.main.head + 1)).toBe(":");
    expect(document.activeElement).toBe(screen.getByRole("textbox"));
  });
});
