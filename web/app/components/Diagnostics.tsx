"use client";
// Diagnostics of a mapping check, by severity, each with its source location. Warnings
// (SCHEMA_OPAQUE, UNIT_UNCHECKED, TYPE_MAY_BE_MISSING, ...) are always listed, and a check
// with warnings is shown as "checks out with notes", never as a plain green pass.
import { checkState, severityOf, sortDiagnostics, type Diag } from "@/lib/diagnostics";
import { hasKey, useI18n } from "@/lib/i18n";
import { Where } from "../ui";

export function DiagnosticsList({ diagnostics, onJump, id }: { diagnostics: Diag[]; onJump?: (line: number, col: number) => void; id?: string }) {
  const { t } = useI18n();
  if (diagnostics.length === 0) return null;
  return (
    <ul className="diags" id={id}>
      {sortDiagnostics(diagnostics).map((d, i) => {
        const sev = severityOf(d);
        return (
          <li key={i} className={`diag diag-${sev}`}>
            <span className={`sev sev-${sev}`}>{t(`severity.${sev}`)}</span>{" "}
            {hasKey(`diag.${d.code}`) && <strong>{t(`diag.${d.code}`)} </strong>}
            <span>{d.message}</span>{" "}
            <code className="muted">{d.code}</code>{d.path ? <> <code className="muted">{d.path}</code></> : null}{" "}
            {d.span && onJump ? (
              <button type="button" className="link" onClick={() => onJump(d.span!.line, d.span!.col || 1)}>
                <Where span={d.span} />
              </button>
            ) : d.span ? <Where span={d.span} /> : <span className="muted">{t("diag.noLocation")}</span>}
          </li>
        );
      })}
    </ul>
  );
}

/** Outcome of a type check: errors, notes (warnings) or a clean pass. */
export function CheckResult({ diagnostics, onJump }: { diagnostics: Diag[]; onJump?: (line: number, col: number) => void }) {
  const { t } = useI18n();
  const state = checkState(diagnostics);
  const cls = state === "errors" ? "error" : state === "notes" ? "scope" : "ok";
  const title = state === "errors" ? t("mapping.typeErrors") : state === "notes" ? t("mapping.checkNotes") : t("mapping.checkOk");
  return (
    <div className={cls} role={state === "errors" ? "alert" : "status"} data-check={state}>
      <strong>{title}</strong>
      <DiagnosticsList diagnostics={diagnostics} onJump={onJump} />
    </div>
  );
}
