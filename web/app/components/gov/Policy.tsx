"use client";
// Project policy and AI consent (spec §7 policies/version/hash, §17.3; CL-FR-01, CL-FR-37).
// Every change is shown before it is sent and is bound to the version it was made from.
import { useState } from "react";
import { isOwner, can, membersOf, allows, policyChanges, type Caller, type Role } from "@/lib/access";
import { api, ApiError } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { keys } from "@/lib/queries";
import { govKeys, useGovAction, usePolicyVersions } from "@/lib/queries.gov";
import { ErrorBox } from "../../ui";
import { When } from "./shared";

type Json = Record<string, any>;

const GATES = ["requireVerified", "strictGate", "requireSignature"] as const;
const RETENTION = ["evidenceDays", "rawDays", "auditDays"] as const;
const CONSENTS = ["off", "local", "external"] as const;
export const POLICY_FIELDS = ["aiConsent", "allowSelfApproval", "requireVerified", "strictGate", "requireSignature", "retention", "domainReviewers"] as const;

/** The editable fields of a policy document. */
const editable = (p: Json): Json => Object.fromEntries(POLICY_FIELDS.map((k) => [k, p[k]]));

export function PolicyValue({ field, v }: { field: string; v: any }) {
  const { t } = useI18n();
  if (typeof v === "boolean") return <>{t(v ? "policy.on" : "policy.off")}</>;
  if (field === "aiConsent") return <>{t(`policy.consent.${v}`)}</>;
  if (Array.isArray(v)) return v.length ? <code>{v.join(", ")}</code> : <>{t("policy.everyApprover")}</>;
  if (v && typeof v === "object") return <>{RETENTION.map((k) => `${t(`policy.${k}`)}: ${v[k]}`).join("; ")}</>;
  return <>{String(v ?? "—")}</>;
}

/** `onConflict` gets the refusal of a change made from an outdated version, and null once a
 *  change is saved: the current policy replaces this form, so the page has to show it. */
export function PolicyForm({ policy, project, caller, onConflict }: { policy: Json; project: Json; caller: Caller; onConflict: (e: ApiError | null) => void }) {
  const { t } = useI18n();
  const base = editable(policy);
  const [draft, setDraft] = useState<Json>(base);
  const [agreed, setAgreed] = useState(false);
  const set = (patch: Json) => { setDraft((d) => ({ ...d, ...patch })); setAgreed(false); };
  const changes = policyChanges(base, draft);
  const weaker = changes.some((c) => c.weaker);
  const badDays = RETENTION.filter((k) => !/^[1-9]\d{0,3}$/.test(String(draft.retention[k])) || Number(draft.retention[k]) > 3650);
  const save = useGovAction(
    () => api("PUT", `/v1/projects/${project.id}/policy`, { baseVersion: policy.version, ...Object.fromEntries(changes.map((c) => [c.field, c.field === "retention" ? Object.fromEntries(RETENTION.map((k) => [k, Number(draft.retention[k])])) : c.to])) }),
    () => [govKeys.policy(project.id), govKeys.policyVersions(project.id), keys.project(project.id)],
  );
  // Awaited rather than given to `mutate`: the per-call callbacks do not run once the new
  // version has replaced this form.
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await save.mutateAsync(undefined);
      onConflict(null);
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) onConflict(err);
    }
  };
  const manage = can(caller, "manage") !== "no";
  const owner = isOwner(caller) !== "no";
  const reviewers = membersOf(project).filter((m) => allows(m.role as Role, "approve")).map((m) => m.id);
  const named: string[] = draft.domainReviewers;
  const options = [...reviewers, ...base.domainReviewers.filter((x: string) => !reviewers.includes(x))];
  return (
    <form className="grid-form" onSubmit={submit}>
      {!manage && <p className="marker" role="note">{t("policy.needManager")}</p>}
      <fieldset disabled={!manage}>
        <legend>{t("policy.gates")}</legend>
        {GATES.map((k) => (
          <div key={k} style={{ marginBottom: 8 }}>
            <label className="check"><input type="checkbox" checked={draft[k]} onChange={(e) => set({ [k]: e.target.checked })} aria-describedby={`h-${k}`} />{t(`policy.field.${k}`)}</label>
            <p className="why" id={`h-${k}`}>{t(`policy.help.${k}`)}</p>
          </div>
        ))}
      </fieldset>
      <fieldset disabled={!manage || !owner}>
        <legend>{t("policy.duties")}</legend>
        {manage && !owner && <p className="why">{t("policy.ownerOnly")}</p>}
        <label className="check"><input type="checkbox" checked={draft.allowSelfApproval} onChange={(e) => set({ allowSelfApproval: e.target.checked })} aria-describedby="h-self" />{t("policy.field.allowSelfApproval")}</label>
        <p className="why" id="h-self">{t("policy.help.allowSelfApproval")}</p>
        <h3>{t("policy.field.domainReviewers")}</h3>
        <p className="why">{t("policy.help.domainReviewers")}</p>
        {options.map((id) => (
          <label key={id} className="check" style={{ marginRight: 14 }}><input type="checkbox" checked={named.includes(id)} onChange={(e) => set({ domainReviewers: (e.target.checked ? [...named, id] : named.filter((x) => x !== id)).sort() })} /><span><code>{id}</code>{!reviewers.includes(id) && <span className="muted"> ({t("policy.cannotReview")})</span>}</span></label>
        ))}
      </fieldset>
      <fieldset disabled={!manage}>
        <legend>{t("policy.ai")}</legend>
        <p className="why">{t("policy.aiHelp")}</p>
        {CONSENTS.map((c) => (
          <div key={c}><label className="check"><input type="radio" name="consent" checked={draft.aiConsent === c} onChange={() => set({ aiConsent: c })} /><span>{t(`policy.consent.${c}`)} <span className="muted small">{t(`policy.consentHelp.${c}`)}</span></span></label></div>
        ))}
      </fieldset>
      <fieldset disabled={!manage}>
        <legend>{t("policy.field.retention")}</legend>
        <p className="why">{t("policy.retentionHelp")}</p>
        <div className="row">{RETENTION.map((k) => <label key={k}>{t(`policy.${k}`)}<input inputMode="numeric" size={6} value={draft.retention[k]} aria-invalid={badDays.includes(k)} onChange={(e) => set({ retention: { ...draft.retention, [k]: /^\d{1,4}$/.test(e.target.value) ? Number(e.target.value) : e.target.value } })} /></label>)}</div>
        {badDays.length > 0 && <p className="field-error" role="alert">{t("policy.badDays")}</p>}
      </fieldset>
      {changes.length > 0 && (
        <div className={weaker ? "scope" : "panel"} role="status">
          <strong>{t("policy.pending", { n: Number(policy.version) + 1 })}</strong>
          <ul>{changes.map((c) => <li key={c.field}>{t(`policy.field.${c.field}`)}: <PolicyValue field={c.field} v={c.from} /> → <PolicyValue field={c.field} v={c.to} /> {c.weaker && <strong className="scope-inline">{t("policy.relaxes")}</strong>}</li>)}</ul>
          {weaker && <label className="check"><input type="checkbox" checked={agreed} onChange={(e) => setAgreed(e.target.checked)} />{t("policy.agree")}</label>}
        </div>
      )}
      <div className="row">
        <button type="submit" disabled={!manage || changes.length === 0 || badDays.length > 0 || (weaker && !agreed) || save.isPending}>{t("policy.save")}</button>
        <button type="button" className="link" disabled={changes.length === 0} onClick={() => set(base)}>{t("policy.discard")}</button>
      </div>
      <ErrorBox error={save.error instanceof ApiError && save.error.status === 409 ? null : save.error} />
    </form>
  );
}

export function PolicyHistory({ projectId }: { projectId: string }) {
  const { t } = useI18n();
  const versions = usePolicyVersions(projectId);
  const list: Json[] = (versions.data ?? []).slice().reverse();
  return (
    <details className="panel">
      <summary>{t("policy.historyTitle")}</summary>
      <ErrorBox error={versions.error} />
      {versions.data && list.length === 0 && <p className="muted">{t("policy.historyEmpty")}</p>}
      <ul className="diags">
        {list.map((v) => (
          <li key={v.id}><strong>{t("policy.versionN", { n: v.version })}</strong> · <code>{v.changedBy}</code> · <When ms={v.changedAt} />
            <ul>{Object.entries<Json>(v.changes ?? {}).map(([k, c]) => <li key={k}>{t(`policy.field.${k}`)}: <PolicyValue field={k} v={c.from} /> → <PolicyValue field={k} v={c.to} /></li>)}</ul>
          </li>
        ))}
      </ul>
    </details>
  );
}
