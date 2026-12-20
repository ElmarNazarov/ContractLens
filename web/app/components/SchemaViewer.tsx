"use client";
// Format viewer (spec §3 Project Builder): the canonical schema as a keyboard-navigable tree
// (WAI-ARIA tree pattern: arrow keys, Home/End, Enter/Space) with a chip per constraint,
// opaque types and unsupported source constraints marked inline at their fields.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { flaggedPaths, schemaTree, visible, type TreeNode } from "@/lib/schemaTree";
import { useI18n } from "@/lib/i18n";
import { Chip, Where } from "../ui";

type Json = Record<string, any>;

export function SchemaViewer({ ir, diagnostics = [], label }: { ir: Json; diagnostics?: Json[]; label: string }) {
  const { t } = useI18n();
  const { roots, unattached } = useMemo(() => schemaTree(ir), [ir]);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set([...roots.map((r) => r.id), ...flaggedPaths(roots)]));
  const items = visible(roots, expanded);
  const [active, setActive] = useState<string | null>(items[0]?.node.id ?? null);
  const [moved, setMoved] = useState(false);
  const refs = useRef(new Map<string, HTMLLIElement>());

  useEffect(() => {
    if (moved && active) refs.current.get(active)?.focus();
  }, [active, moved]);

  const byId = new Map<string, TreeNode>();
  const parents = new Map<string, TreeNode | null>();
  const index = (xs: TreeNode[], parent: TreeNode | null) => xs.forEach((x) => { byId.set(x.id, x); parents.set(x.id, parent); index(x.children, x); });
  index(roots, null);

  const toggle = (id: string, open?: boolean) =>
    setExpanded((e) => {
      const n = new Set(e);
      if (open ?? !n.has(id)) n.add(id);
      else n.delete(id);
      return n;
    });

  const onKey = (e: KeyboardEvent, x: TreeNode) => {
    const pos = items.findIndex((i) => i.node.id === x.id);
    const go = (id: string | undefined) => { if (id) { setMoved(true); setActive(id); } };
    switch (e.key) {
      case "ArrowDown": go(items[pos + 1]?.node.id); break;
      case "ArrowUp": go(items[pos - 1]?.node.id); break;
      case "Home": go(items[0]?.node.id); break;
      case "End": go(items[items.length - 1]?.node.id); break;
      case "ArrowRight":
        if (x.children.length && !expanded.has(x.id)) toggle(x.id, true);
        else if (x.children.length) go(x.children[0].id);
        break;
      case "ArrowLeft":
        if (x.children.length && expanded.has(x.id)) toggle(x.id, false);
        else go(parents.get(x.id)?.id);
        break;
      case "Enter":
      case " ":
        if (x.children.length) toggle(x.id);
        break;
      default:
        return;
    }
    e.preventDefault();
  };

  const siblings = (x: TreeNode) => (parents.get(x.id)?.children ?? roots);

  return (
    <div className="schema-viewer">
      <ul role="tree" aria-label={label} className="tree">
        {items.map(({ node: x, level }) => {
          const sib = siblings(x);
          const open = expanded.has(x.id);
          return (
            <li
              key={x.id}
              ref={(el) => { if (el) refs.current.set(x.id, el); else refs.current.delete(x.id); }}
              role="treeitem"
              aria-level={level}
              aria-setsize={sib.length}
              aria-posinset={sib.indexOf(x) + 1}
              aria-expanded={x.children.length ? open : undefined}
              aria-selected={active === x.id}
              tabIndex={active === x.id ? 0 : -1}
              className={`node${x.opaque || x.unsupported.length ? " flagged" : ""}`}
              style={{ paddingLeft: `${(level - 1) * 18 + 4}px` }}
              onKeyDown={(e) => onKey(e, x)}
              onClick={(e) => { e.stopPropagation(); setActive(x.id); if (x.children.length) toggle(x.id); }}
              onFocus={() => setActive(x.id)}
            >
              <span className="twisty" aria-hidden="true">{x.children.length ? (open ? "▾" : "▸") : "·"}</span>
              <strong className="mono">{x.label}</strong> <span className="ty">{t(x.typeKey, x.typeVars)}</span>
              {x.chips.map((c, i) => <Chip key={i} text={t(c.key, c.vars)} tone={c.tone} />)}
              {x.source?.line ? <span className="muted"> · {t("diag.line", { line: x.source.line })}</span> : null}
              {x.opaque !== undefined && <div className="unsupported">{t("schema.opaque", { reason: x.opaque })}</div>}
              {x.unsupported.map((u, i) => (
                <div key={i} className="unsupported">{t("schema.unsupportedAt", { keyword: u.keyword, reason: u.reason })} <code>{u.path}</code></div>
              ))}
            </li>
          );
        })}
      </ul>
      {unattached.length > 0 && (
        <div className="unsupported-list">
          <strong>{t("schema.unsupportedSchema")}</strong>
          <ul>{unattached.map((u, i) => <li key={i} className="unsupported"><code>{u.path || "/"}</code> {t("schema.unsupportedAt", { keyword: u.keyword, reason: u.reason })}</li>)}</ul>
        </div>
      )}
      {diagnostics.length > 0 && (
        <div className="unsupported-list">
          <strong>{t("schema.diagnostics")}</strong>
          <ul>
            {diagnostics.map((d, i) => (
              <li key={i}><span className={`sev sev-${d.severity ?? "error"}`}>{t(`severity.${d.severity ?? "error"}`)}</span> <code>{d.path || "/"}</code> <Where span={d.span} /> {d.message} <code className="muted">{d.code}</code></li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
