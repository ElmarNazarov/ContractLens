// Replaces contract sections in a mapping's text and leaves every other byte alone. The text
// is located with the YAML grammar of the editor and nothing is evaluated. When the document
// is not one plain mapping, or the result does not read back as expected, the edit is
// refused instead of guessed (CL-FR-10).
import { yamlLanguage } from "@codemirror/lang-yaml";
import { ExactNumber, stringify } from "./json";

type SyntaxNode = ReturnType<typeof yamlLanguage.parser.parse>["topNode"];

export type TextEdit = { ok: true; text: string; lostComments: string[] } | { ok: false; key: string };

interface Entry { key: string; from: number; to: number; comments: string[] }
interface Root { flow: boolean; from: number; to: number; entries: Entry[] }

const children = (n: SyntaxNode) => {
  const out: SyntaxNode[] = [];
  for (let c = n.firstChild; c; c = c.nextSibling) out.push(c);
  return out;
};

function keyText(raw: string): string | null {
  const s = raw.trim();
  if (s.startsWith('"')) {
    try { return JSON.parse(s) as string; } catch { return null; }
  }
  return s.startsWith("'") ? s.slice(1, -1).replaceAll("''", "'") : s;
}

/** Top-level entries of the one mapping in `text`, or null when it has another shape. */
function root(text: string): Root | null {
  const tree = yamlLanguage.parser.parse(text);
  let bad = false;
  tree.iterate({ enter: (n) => { if (n.type.isError || ["Anchor", "Alias", "Tag", "Directive"].includes(n.name)) bad = true; } });
  const docs = children(tree.topNode).filter((n) => n.name === "Document");
  if (bad || docs.length !== 1) return null;
  const map = children(docs[0]).filter((n) => n.name !== "Comment" && n.name !== "DirectiveEnd" && n.name !== "DocEnd");
  if (map.length !== 1 || !["BlockMapping", "FlowMapping"].includes(map[0].name)) return null;
  const entries: Entry[] = [];
  for (const pair of children(map[0]).filter((n) => n.name === "Pair")) {
    const k = pair.getChild("Key");
    const key = k && keyText(text.slice(k.from, k.to));
    if (!key || entries.some((e) => e.key === key)) return null;
    const comments: string[] = [];
    pair.cursor().iterate((n) => { if (n.name === "Comment") comments.push(text.slice(n.from, n.to)); });
    entries.push({ key, from: pair.from, to: pair.to, comments });
  }
  return { flow: map[0].name === "FlowMapping", from: map[0].from, to: map[0].to, entries };
}

const RESERVED = /^(?:true|false|null|yes|no|on|off|y|n)$/i;
const scalar = (v: unknown): string => {
  if (typeof v === "string") return /^[A-Za-z_][A-Za-z0-9_.-]*$/.test(v) && !RESERVED.test(v) ? v : JSON.stringify(v);
  return v instanceof ExactNumber ? v.text : stringify(v);
};

function block(v: unknown, indent: string): string[] {
  if (Array.isArray(v)) {
    return v.flatMap((x) => {
      if (Array.isArray(x)) return [`${indent}- [${x.map(scalar).join(", ")}]`];
      if (x && typeof x === "object" && !(x instanceof ExactNumber)) {
        const lines = block(x, `${indent}  `);
        return [`${indent}- ${lines[0].slice(indent.length + 2)}`, ...lines.slice(1)];
      }
      return [`${indent}- ${scalar(x)}`];
    });
  }
  return Object.entries(v as Record<string, unknown>).flatMap(([k, x]) => entry(k, x, indent));
}

function entry(k: string, v: unknown, indent: string): string[] {
  const key = `${indent}${scalar(k)}:`;
  if (Array.isArray(v)) {
    if (v.every((x) => typeof x === "string")) return [`${key} [${v.map(scalar).join(", ")}]`];
    return [key, ...block(v, `${indent}  `)];
  }
  if (v && typeof v === "object" && !(v instanceof ExactNumber)) return Object.keys(v).length ? [key, ...block(v, `${indent}  `)] : [`${key} {}`];
  return [`${key} ${scalar(v)}`];
}

/** `text` with each section in `sections` replaced, added or (null) removed. */
export function replaceSections(text: string, sections: Record<string, unknown>): TextEdit {
  const r = root(text);
  if (!r || r.entries.length === 0) return { ok: false, key: "policy.textShape" };
  const eol = text.includes("\r\n") ? "\r\n" : "\n";
  const lineStart = (i: number) => text.lastIndexOf("\n", i - 1) + 1;
  const indent = text.slice(lineStart(r.entries[0].from), r.entries[0].from);
  if (!r.flow && indent.trim()) return { ok: false, key: "policy.textShape" };
  const write = (k: string, v: unknown) => (r.flow ? `${JSON.stringify(k)}: ${stringify(v)}` : entry(k, v, indent).join(eol).slice(indent.length));

  const edits: Array<{ from: number; to: number; insert: string }> = [];
  const lostComments: string[] = [];
  for (const k of Object.keys(sections)) {
    const at = r.entries.findIndex((e) => e.key === k);
    const v = sections[k];
    const e = r.entries[at];
    if (e) {
      lostComments.push(...e.comments);
      if (v !== null) edits.push({ from: e.from, to: e.to, insert: write(k, v) });
      else if (r.flow) {
        const last = at === r.entries.length - 1;
        if (r.entries.length === 1) edits.push({ from: e.from, to: e.to, insert: "" });
        else if (last) edits.push({ from: r.entries[at - 1].to, to: e.to, insert: "" });
        else edits.push({ from: e.from, to: r.entries[at + 1].from, insert: "" });
      } else {
        const end = text.indexOf("\n", e.to);
        const tail = text.slice(e.to, end < 0 ? text.length : end).trim();
        if (tail) lostComments.push(tail);
        edits.push({ from: lineStart(e.from), to: end < 0 ? text.length : end + 1, insert: "" });
      }
    } else if (v !== null) {
      if (r.flow) edits.push({ from: r.to - 1, to: r.to - 1, insert: `, ${write(k, v)}` });
      else {
        // Before the expressions, so that the contract reads first.
        const before = r.entries.find((x) => x.key === "mapping");
        const pos = before ? lineStart(before.from) : text.length;
        const gap = !before && !text.endsWith("\n") ? eol : "";
        edits.push({ from: pos, to: pos, insert: `${gap}${indent}${write(k, v)}${eol}` });
      }
    }
  }
  let out = text;
  edits.map((e, i) => ({ ...e, i })).sort((a, b) => b.from - a.from || b.i - a.i).forEach((e) => { out = out.slice(0, e.from) + e.insert + out.slice(e.to); });

  // Read the result back: the same other entries, byte for byte, and exactly the wanted keys.
  const after = root(out);
  const others = (t: string, x: Root) => x.entries.filter((e) => !(e.key in sections)).map((e) => t.slice(e.from, e.to));
  const wanted = Object.keys(sections).filter((k) => sections[k] !== null).sort();
  const got = after?.entries.map((e) => e.key).filter((k) => k in sections).sort();
  if (!after || JSON.stringify(others(text, r)) !== JSON.stringify(others(out, after)) || JSON.stringify(wanted) !== JSON.stringify(got)) return { ok: false, key: "policy.textShape" };
  return { ok: true, text: out, lostComments };
}
