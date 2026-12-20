"use client";
import { useState } from "react";
import { ApiError } from "@/lib/api";
import { hasKey, useI18n } from "@/lib/i18n";
import type { Cell } from "@/lib/witness";
import type { VerdictView } from "@/lib/verdict";

/** "line 4, column 19" in the current language. */
export function Where({ span }: { span?: { line: number; col: number } | null }) {
  const { t } = useI18n();
  if (!span) return null;
  return <span className="where">{span.col ? t("diag.lineCol", { line: span.line, col: span.col }) : t("diag.line", { line: span.line })}</span>;
}

export function ErrorBox({ error }: { error: unknown }) {
  const { t } = useI18n();
  if (!error) return null;
  const e = error instanceof ApiError ? error : null;
  const title = e && hasKey(`error.${e.code}`) ? t(`error.${e.code}`) : t("error.prefix");
  return (
    <div className="error" role="alert">
      <strong>{title}</strong> <span className="muted">{e ? `${e.detail} (${e.code})` : String(error)}</span>
      {e && e.errors.length > 0 && (
        <ul>
          {e.errors.map((d, i) => (
            <li key={i}><code>{d.path || "/"}</code> <Where span={d.span} />: {d.message}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function Loading() {
  const { t } = useI18n();
  return <p className="muted" role="status">{t("common.loading")}</p>;
}

export function Status({ s }: { s: string }) {
  const { t } = useI18n();
  const known = hasKey(`status.${s}`);
  return <span className={`badge t-${known ? s : "UNKNOWN"}`}>{known ? t(`status.${s}`) : s}</span>;
}

/** Translated label of a verdict view; unknown raw values are shown as they are. */
export function verdictLabel(t: (k: string, v?: Record<string, string>) => string, v: VerdictView): string {
  return hasKey(v.labelKey) ? t(v.labelKey) : (v.recorded ?? v.kind);
}

export function VerdictBadge({ v }: { v: VerdictView }) {
  const { t } = useI18n();
  return <span className={`badge ${v.className}`} title={v.reason ?? (v.reasonKey ? t(v.reasonKey, v.reasonVars) : undefined)}>{verdictLabel(t, v)}</span>;
}

/** Why a result is stale or cannot gate compilation. */
export function VerdictReason({ v }: { v: VerdictView }) {
  const { t } = useI18n();
  const text = v.reason ?? (v.reasonKey ? t(v.reasonKey, v.reasonVars) : null);
  return text ? <span>{text}</span> : null;
}

export function Chip({ text, tone }: { text: string; tone?: string }) {
  return <span className={`chip${tone ? ` chip-${tone}` : ""}`}>{text}</span>;
}

/** A witness value: Missing, null and values look different, also without colour. */
export function ValueCell({ c }: { c: Cell }) {
  const { t } = useI18n();
  switch (c.kind) {
    case "missing":
      return <span className="cell cell-missing">{t("lab.missing")}</span>;
    case "null":
      return <span className="cell cell-null">null</span>;
    case "absent":
      return <span className="cell cell-absent">{t("lab.absent")}</span>;
    default:
      return <code className={`cell cell-${c.type}`}>{c.text}</code>;
  }
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const { t } = useI18n();
  const [done, setDone] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setDone(true);
      setTimeout(() => setDone(false), 2000);
    } catch {
      setDone(false);
    }
  };
  return (
    <button type="button" className="quiet small" onClick={copy}>
      {done ? t("common.copied") : t("common.copy")}<span className="sr-only"> {label}</span>
    </button>
  );
}
