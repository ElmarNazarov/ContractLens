"use client";
// Parts shared by the governance screens: project navigation, decision states, contract
// changes and the list of people who may review a weakening.
import "./gov.css";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { useId, useState, type ReactNode } from "react";
import { eligibleReviewers } from "@/lib/access";
import { ApiError } from "@/lib/api";
import type { Change } from "@/lib/contract";
import { hasKey, useI18n } from "@/lib/i18n";
import { ErrorBox } from "../../ui";

type Json = Record<string, any>;

export function ProjectNav({ projectId }: { projectId: string }) {
  const { t } = useI18n();
  const path = usePathname();
  const base = `/projects/${projectId}`;
  const items = [["", "policy.nav.overview"], ["/approvals", "policy.nav.approvals"], ["/annotations", "policy.nav.annotations"], ["/drift", "drift.link"], ["/compositions", "compose.link"], ["/settings", "policy.nav.settings"], ["/audit", "policy.nav.audit"]];
  return (
    <nav aria-label={t("policy.nav.label")}>
      <ul className="tabs">
        {items.map(([p, k]) => <li key={p}><Link href={`${base}${p}`} aria-current={path === `${base}${p}` ? "page" : undefined}>{t(k)}</Link></li>)}
      </ul>
    </nav>
  );
}

/** A server timestamp (ms) in the reader's language. */
export function When({ ms }: { ms: unknown }) {
  const { lang } = useI18n();
  const d = typeof ms === "number" ? new Date(ms) : null;
  if (!d || Number.isNaN(d.getTime())) return <span>—</span>;
  return <time dateTime={d.toISOString()}>{new Intl.DateTimeFormat(lang, { dateStyle: "medium", timeStyle: "short" }).format(d)}</time>;
}

const STATES = ["pending", "approved", "denied", "expired", "revoked", "active"];
export function StateBadge({ s }: { s: string }) {
  const { t } = useI18n();
  return <span className={`state state-${STATES.includes(s) ? s : "expired"}`}>{hasKey(`approvals.state.${s}`) ? t(`approvals.state.${s}`) : s}</span>;
}

/** A button that asks once more before it acts; with `reasonLabel` it needs a written reason. */
export function ConfirmButton({ label, confirm, text, reasonLabel, danger, busy, disabled, describedBy, onConfirm }: {
  label: ReactNode; confirm: string; text: string; reasonLabel?: string; danger?: boolean; busy?: boolean; disabled?: boolean; describedBy?: string; onConfirm: (reason: string) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [reason, setReason] = useState("");
  const id = useId();
  if (!open) return <button type="button" className={danger ? "danger" : "quiet"} disabled={disabled || busy} aria-describedby={describedBy} onClick={() => setOpen(true)}>{label}</button>;
  return (
    <form className="panel grid-form" aria-labelledby={id} onSubmit={(e) => { e.preventDefault(); onConfirm(reason.trim()); setOpen(false); setReason(""); }}>
      <p id={id} style={{ margin: 0 }}>{text}</p>
      {reasonLabel && <label>{reasonLabel}<textarea className="short" value={reason} onChange={(e) => setReason(e.target.value)} required maxLength={2000} autoFocus /></label>}
      <div className="row">
        <button type="submit" className={danger ? "danger" : undefined} disabled={busy || (!!reasonLabel && !reason.trim())} autoFocus={!reasonLabel}>{confirm}</button>
        <button type="button" className="quiet" onClick={() => setOpen(false)}>{t("approvals.cancel")}</button>
      </div>
    </form>
  );
}

/** Contract changes, each with its effect in words, its place and both values. */
export function ChangeList({ changes, label }: { changes: Change[]; label: string }) {
  const { t } = useI18n();
  if (changes.length === 0) return <p className="muted">{t("approvals.noChanges")}</p>;
  return (
    <ul className="changes" aria-label={label}>
      {changes.map((c) => (
        <li key={`${c.effect} ${c.kind} ${c.at}`} className={`e-${c.effect}`} data-effect={c.effect}>
          <span className="effect">{t(`approvals.effect.${c.effect}`)}</span>
          {t(c.effect === "strengthens" ? `approvals.tighter.${c.kind}` : `approvals.change.${c.kind}`)} <code>{c.at}</code>
          <dl className="values">
            <dt>{t("approvals.before")}</dt><dd>{c.before === null ? <em>{t("approvals.none")}</em> : <code>{c.before}</code>}</dd>
            <dt>{t("approvals.after")}</dt><dd>{c.after === null ? <em>{t("approvals.none")}</em> : <code>{c.after}</code>}</dd>
          </dl>
        </li>
      ))}
    </ul>
  );
}

/** Weakenings as the server recorded them (`{kind, at, detail}`). */
export function RecordedWeakenings({ items, label }: { items: Json[]; label: string }) {
  const { t } = useI18n();
  return (
    <ul className="changes" aria-label={label}>
      {items.map((w, i) => (
        <li key={i} className="e-weakens"><span className="effect">{t("approvals.effect.weakens")}</span>{hasKey(`approvals.change.${w.kind}`) ? t(`approvals.change.${w.kind}`) : w.kind} <code>{w.at}</code><div className="small muted">{w.detail}</div></li>
      ))}
    </ul>
  );
}

/** Who may review a weakening of this project's contracts. */
export function Reviewers({ project, policy, author, requester }: { project?: Json; policy?: Json; author?: string | null; requester?: string | null }) {
  const { t } = useI18n();
  if (!project || !policy) return null;
  const who = eligibleReviewers(project, policy, author, requester);
  const named = (policy.domainReviewers ?? []).length > 0;
  return (
    <div className="small">
      <p>{t(named ? "approvals.whoNamed" : "approvals.whoAny")}</p>
      {who.length ? <p>{t("approvals.eligible")}: {who.map((id) => <code key={id} className="op">{id}</code>)}</p> : <p className="scope-inline">{t("approvals.nobody")}</p>}
    </div>
  );
}

/** A refusal of the server; weakenings in an APPROVAL_REQUIRED answer are listed as such. */
export function Refusal({ error, children }: { error: unknown; children?: ReactNode }) {
  const { t } = useI18n();
  const weak = error instanceof ApiError && error.code === "APPROVAL_REQUIRED" ? (error.errors as unknown as Json[]).filter((e) => e.kind && e.at) : [];
  if (!weak.length) return <ErrorBox error={error} />;
  return (
    <div className="error" role="alert">
      <strong>{t("approvals.weakensRefused")}</strong>
      <RecordedWeakenings items={weak} label={t("approvals.weakenings")} />
      {children}
    </div>
  );
}
