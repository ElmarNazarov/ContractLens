"use client";
// Review of schema annotation sets (CL-FR-08): what a field means, its unit, identity,
// personal data, authority and provenance. A set is bound to one schema revision and has no
// effect until somebody else approves it.
import { useState } from "react";
import { annotationBlock, can, type Caller } from "@/lib/access";
import { api } from "@/lib/api";
import { fieldPaths } from "@/lib/contract";
import { useI18n } from "@/lib/i18n";
import { govKeys, learnCaller, useAnnotationSets, useGovAction } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../ui";
import { ConfirmButton, StateBadge, When } from "./shared";

type Json = Record<string, any>;

export const TEXT_KEYS = ["unit", "dimension", "meaning", "authority", "provenance", "currencyField"] as const;
const FLAG_KEYS = ["identity", "pii"] as const;

/** Annotations without their unset members. */
const clean = (a: Json): Json => Object.fromEntries(Object.entries(a).filter(([, v]) => v !== false && v !== "" && v !== null && v !== undefined));

function Values({ a }: { a: Json }) {
  const { t } = useI18n();
  const entries = Object.entries(clean(a ?? {}));
  if (!entries.length) return <em className="muted">{t("annotations.empty")}</em>;
  return <>{entries.map(([k, v]) => <div key={k}><span className="muted">{t(`annotations.key.${k}`)}</span>{v === true ? "" : <>: <span className="break">{String(v)}</span></>}</div>)}</>;
}

function SetCard({ s, caller, project, current }: { s: Json; caller: Caller; project?: Json; current: Map<string, Json> }) {
  const { t } = useI18n();
  const decide = useGovAction((to: "approve" | "revoke") => api<Json>("POST", `/v1/annotation-sets/${s.id}/${to}`), () => [govKeys.annotationSets(s.schemaRevisionId), ["versionJobs"], ["job"]]);
  const block = annotationBlock(caller, s, project);
  const mayRevoke = can(caller, "approve") !== "no";
  const stale: Json[] | null = decide.data?.staleMappingVersions ?? null;
  return (
    <article className="panel" aria-label={t("annotations.setBy", { by: s.createdBy })}>
      <div className="row"><StateBadge s={s.state} /> <span className="small muted">{t("annotations.setBy", { by: s.createdBy })} · <When ms={s.createdAt} /></span></div>
      {s.note && <p>{s.note}</p>}
      <table className="stack">
        <thead><tr><th scope="col">{t("annotations.field")}</th><th scope="col">{t("annotations.imported")}</th><th scope="col">{t("annotations.proposed")}</th></tr></thead>
        <tbody>{Object.entries<Json>(s.fields ?? {}).map(([f, a]) => <tr key={f}><th scope="row"><code>{f}</code></th><td data-label={t("annotations.imported")}><Values a={current.get(f) ?? {}} /></td><td data-label={t("annotations.proposed")}><Values a={a} /></td></tr>)}</tbody>
      </table>
      {s.approvedBy && <p className="small">{t("mapping.approvedBy")} <code>{s.approvedBy}</code> · <When ms={s.approvedAt} /></p>}
      {s.revokedBy && <p className="small">{t("approvals.revokedBy")} <code>{s.revokedBy}</code> · <When ms={s.revokedAt} /></p>}
      {s.state !== "revoked" && (
        <div className="row" style={{ marginTop: 10 }}>
          {s.state === "pending" && <ConfirmButton label={t("approvals.approve")} confirm={t("annotations.approveConfirm")} text={t("annotations.approveText")} disabled={!!block} busy={decide.isPending} describedBy={block ? `why-${s.id}` : undefined} onConfirm={() => decide.mutate("approve")} />}
          <ConfirmButton danger label={t(s.state === "pending" ? "approvals.reject" : "approvals.revoke")} confirm={t(s.state === "pending" ? "approvals.reject" : "approvals.revoke")} text={t(s.state === "pending" ? "annotations.rejectText" : "annotations.revokeText")} disabled={!mayRevoke} busy={decide.isPending} describedBy={mayRevoke ? undefined : `why-${s.id}`} onConfirm={() => decide.mutate("revoke")} />
        </div>
      )}
      {block && s.state === "pending" && <p className="why" id={`why-${s.id}`}>{t(block)}</p>}
      {!mayRevoke && s.state === "approved" && <p className="why" id={`why-${s.id}`}>{t("annotations.needApprover")}</p>}
      <ErrorBox error={decide.error} />
      {stale && <p role="status" className={stale.length ? "scope" : "muted"}>{stale.length ? t("annotations.staleCount", { n: stale.length }) : t("annotations.staleNone")}</p>}
    </article>
  );
}

const BLANK: Json = { unit: "", dimension: "", meaning: "", authority: "", provenance: "", currencyField: "", identity: false, pii: false };

function Propose({ revision, current, disabled }: { revision: Json; current: Map<string, Json>; disabled: boolean }) {
  const { t } = useI18n();
  const [field, setField] = useState("");
  const [a, setA] = useState<Json>(BLANK);
  const [fields, setFields] = useState<Record<string, Json>>({});
  const [note, setNote] = useState("");
  const submit = useGovAction(() => api<Json>("POST", `/v1/schema-revisions/${revision.id}/annotation-sets`, { fields, schemaDigest: revision.sourceDigest, note: note.trim() || null }), () => [govKeys.annotationSets(revision.id)]);
  const choose = (f: string) => { setField(f); setA({ ...BLANK, ...(fields[f] ?? current.get(f) ?? {}) }); };
  const count = Object.keys(fields).length;
  return (
    <form className="grid-form" onSubmit={(e) => { e.preventDefault(); submit.mutate(undefined, { onSuccess: (r) => { learnCaller(r); setFields({}); setNote(""); choose(""); } }); }}>
      <fieldset disabled={disabled} className="grid-form">
        <legend className="sr-only">{t("annotations.proposeTitle")}</legend>
        <label>{t("annotations.field")}<select value={field} onChange={(e) => choose(e.target.value)}><option value="">—</option>{[...current.keys()].map((f) => <option key={f} value={f}>{f}</option>)}</select></label>
        {field && (
          <>
            <p className="why">{t("annotations.replaceHelp")}</p>
            <div className="row">{TEXT_KEYS.map((k) => <label key={k}>{t(`annotations.key.${k}`)}<input value={a[k] ?? ""} onChange={(e) => setA({ ...a, [k]: e.target.value })} maxLength={500} /></label>)}</div>
            <div className="row">{FLAG_KEYS.map((k) => <label key={k} className="check"><input type="checkbox" checked={a[k] === true} onChange={(e) => setA({ ...a, [k]: e.target.checked })} />{t(`annotations.key.${k}`)}</label>)}</div>
            <div><button type="button" className="quiet" onClick={() => { setFields({ ...fields, [field]: clean(a) }); choose(""); }}>{t("annotations.addField")}</button></div>
          </>
        )}
        {count > 0 && (
          <ul className="list" aria-label={t("annotations.inSet")}>
            {Object.entries(fields).map(([f, x]) => <li key={f}><div><code>{f}</code><div className="small"><Values a={x} /></div></div><button type="button" className="link" onClick={() => { const { [f]: _, ...rest } = fields; setFields(rest); }}>{t("annotations.removeField")}<span className="sr-only"> {f}</span></button></li>)}
          </ul>
        )}
        <label>{t("annotations.note")}<textarea className="short" value={note} onChange={(e) => setNote(e.target.value)} maxLength={2000} /></label>
        <div><button type="submit" disabled={count === 0 || submit.isPending}>{t("annotations.submit", { n: count })}</button></div>
      </fieldset>
      <ErrorBox error={submit.error} />
    </form>
  );
}

export function AnnotationReview({ revision, caller, project }: { revision: Json; caller: Caller; project?: Json }) {
  const { t } = useI18n();
  const sets = useAnnotationSets(revision.id);
  const current = new Map<string, Json>();
  for (const e of Object.keys(revision.ir?.entities ?? {})) for (const f of fieldPaths(revision.ir, e)) current.set(`${e}.${f.path}`, f.annotations);
  const mayWrite = can(caller, "write") !== "no";
  const list: Json[] = (sets.data ?? []).slice().reverse();
  return (
    <>
      <ErrorBox error={sets.error} />
      {!sets.data ? (!sets.error && <Loading />) : list.length === 0 ? <p className="muted">{t("annotations.none")}</p> : list.map((s) => <SetCard key={s.id} s={s} caller={caller} project={project} current={current} />)}
      <section className="section">
        <h2>{t("annotations.proposeTitle")}</h2>
        <p className="muted small">{t("annotations.proposeHelp")}</p>
        {!mayWrite && <p className="why">{t("policy.needWriter")}</p>}
        <Propose key={revision.id} revision={revision} current={current} disabled={!mayWrite} />
      </section>
    </>
  );
}
