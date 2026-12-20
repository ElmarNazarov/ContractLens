"use client";
// Mapping DSL editor (spec §3 "DSL editor with syntax, source locations, diagnostics, no
// arbitrary script executor"): CodeMirror 6 with YAML highlighting and a lint gutter fed by
// the server's diagnostics. It edits text only; nothing typed here is executed. Tab leaves
// the editor (no tab capture), so keyboard users can always move on.
import { forwardRef, useEffect, useImperativeHandle, useRef } from "react";
import { Annotation, Compartment, EditorSelection, EditorState } from "@codemirror/state";
import { drawSelection, EditorView, highlightActiveLine, highlightActiveLineGutter, keymap, lineNumbers } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { bracketMatching, HighlightStyle, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { yaml } from "@codemirror/lang-yaml";
import { lintGutter, lintKeymap, setDiagnostics } from "@codemirror/lint";
import { tags } from "@lezer/highlight";
import { lintRanges, offsetOf, type Diag } from "@/lib/diagnostics";

export interface CodeEditorHandle {
  focus(): void;
  /** Move the cursor to a 1-based line and column and focus the editor. */
  focusAt(line: number, col: number): void;
}

interface Props {
  value: string;
  onChange: (text: string) => void;
  /** Accessible name of the editing area. */
  label: string;
  describedBy?: string;
  diagnostics?: Diag[];
  minHeight?: number;
}

// Colours come from CSS variables (globals.css) so they keep their contrast in dark mode.
const highlight = HighlightStyle.define([
  { tag: tags.definition(tags.propertyName), color: "var(--hl-key)" },
  { tag: [tags.string, tags.special(tags.string)], color: "var(--hl-string)" },
  { tag: [tags.integer, tags.float, tags.number], color: "var(--hl-number)" },
  { tag: [tags.bool, tags.null, tags.keyword], color: "var(--hl-atom)" },
  { tag: tags.lineComment, color: "var(--ink-soft)", fontStyle: "italic" },
  { tag: [tags.labelName, tags.typeName], color: "var(--cx)" },
]);

const theme = EditorView.theme({
  "&": { border: "1px solid var(--rule)", borderRadius: "var(--radius-control)", background: "var(--panel)", color: "var(--ink)" },
  "&.cm-focused": { outline: "3px solid var(--cobalt)", outlineOffset: "2px" },
  ".cm-scroller": { fontFamily: "var(--mono)", fontSize: "13px", lineHeight: "1.55" },
  ".cm-gutters": { background: "var(--paper)", color: "var(--ink-soft)", borderRight: "1px solid var(--rule)" },
  ".cm-activeLine, .cm-activeLineGutter": { background: "var(--active-line)" },
  ".cm-content": { caretColor: "var(--ink)" },
});

/** Marks a document replaced from the `value` prop, which is not a user edit. */
const external = Annotation.define<boolean>();

const attributes = (label: string, describedBy?: string) =>
  EditorView.contentAttributes.of({ "aria-label": label, ...(describedBy ? { "aria-describedby": describedBy } : {}) });

export const CodeEditor = forwardRef<CodeEditorHandle, Props>(function CodeEditor({ value, onChange, label, describedBy, diagnostics, minHeight = 260 }, ref) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const attrs = useRef(new Compartment());

  useEffect(() => {
    const v = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          highlightActiveLineGutter(),
          highlightActiveLine(),
          drawSelection(),
          history(),
          indentOnInput(),
          bracketMatching(),
          yaml(),
          syntaxHighlighting(highlight),
          lintGutter(),
          keymap.of([...defaultKeymap, ...historyKeymap, ...lintKeymap]),
          EditorView.lineWrapping,
          theme,
          attrs.current.of(attributes(label, describedBy)),
          EditorView.updateListener.of((u) => {
            if (u.docChanged && !u.transactions.some((tr) => tr.annotation(external))) onChangeRef.current(u.state.doc.toString());
          }),
        ],
      }),
    });
    view.current = v;
    return () => {
      v.destroy();
      view.current = null;
    };
    // The editor is created once; later prop changes are applied by the effects below.
  }, []);

  useEffect(() => {
    view.current?.dispatch({ effects: attrs.current.reconfigure(attributes(label, describedBy)) });
  }, [label, describedBy]);

  useEffect(() => {
    const v = view.current;
    if (v && v.state.doc.toString() !== value) v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: value }, annotations: external.of(true) });
  }, [value]);

  useEffect(() => {
    const v = view.current;
    if (!v) return;
    v.dispatch(setDiagnostics(v.state, lintRanges(v.state.doc.toString(), diagnostics ?? [])));
  }, [diagnostics]);

  useImperativeHandle(ref, () => ({
    focus: () => view.current?.focus(),
    focusAt(line: number, col: number) {
      const v = view.current;
      if (!v) return;
      const off = offsetOf(v.state.doc.toString(), line, col);
      v.dispatch({ selection: EditorSelection.cursor(off), scrollIntoView: true });
      v.focus();
    },
  }), []);

  return <div ref={host} className="code-editor" style={{ ["--editor-min" as string]: `${minHeight}px` }} data-testid="code-editor" />;
});
