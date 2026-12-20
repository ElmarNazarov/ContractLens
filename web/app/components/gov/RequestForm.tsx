"use client";
// Asks for one explicit, expiring authorization bound to a digest (spec §7
// approval_requests): accepting a revision's weakenings, or exporting an unproved version.
import { useState } from "react";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { useMappingRevisions, useMappings, useVersions } from "@/lib/queries";
import { govKeys, learnCaller, useGovAction } from "@/lib/queries.gov";
import { Refusal } from "./shared";

type Json = Record<string, any>;

export const ACTIONS = ["loss-acceptance", "compile-unverified", "bundle-unverified"] as const;
const LIFETIMES = [3600, 86400, 259200, 604800];

function ReasonAndLifetime({ reason, setReason, ttl, setTtl }: { reason: string; setReason: (s: string) => void; ttl: number; setTtl: (n: number) => void }) {
  const { t } = useI18n();
  return (
    <>
      <label>{t("approvals.requestReason")}<textarea className="short" value={reason} onChange={(e) => setReason(e.target.value)} required maxLength={2000} /></label>
      <label>{t("approvals.lifetime")}
        <select value={ttl} onChange={(e) => setTtl(Number(e.target.value))}>{LIFETIMES.map((s) => <option key={s} value={s}>{t(`approvals.ttl.${s}`)}</option>)}</select>
      </label>
    </>
  );
}

function useCreate(projectId: string, onCreated: (r: Json) => void) {
  const create = useGovAction((b: Json) => api<Json>("POST", `/v1/projects/${projectId}/approval-requests`, b), () => [govKeys.approvals(projectId)]);
  return { create, send: (b: Json) => create.mutate(b, { onSuccess: (r) => { learnCaller(r); onCreated(r); } }) };
}

/** Request for the domain review of one revision's weakenings. */
export function LossAcceptanceForm({ projectId, revisionId, onCreated }: { projectId: string; revisionId: string; onCreated: (r: Json) => void }) {
  const { t } = useI18n();
  const [reason, setReason] = useState("");
  const [ttl, setTtl] = useState(86400);
  const { create, send } = useCreate(projectId, onCreated);
  return (
    <form className="grid-form" onSubmit={(e) => { e.preventDefault(); send({ action: "loss-acceptance", targetId: revisionId, reason: reason.trim(), ttlSeconds: ttl }); }}>
      <ReasonAndLifetime {...{ reason, setReason, ttl, setTtl }} />
      <div><button type="submit" disabled={create.isPending || !reason.trim()}>{t("approvals.sendLoss")}</button></div>
      <Refusal error={create.error} />
    </form>
  );
}

/** Any approval request: the action, its mapping and the exact revision or version. */
export function RequestForm({ projectId, disabled, onCreated }: { projectId: string; disabled: boolean; onCreated: (r: Json) => void }) {
  const { t } = useI18n();
  const mappings = useMappings(projectId);
  const [action, setAction] = useState<string>(ACTIONS[0]);
  const [mid, setMid] = useState("");
  const [target, setTarget] = useState("");
  const [reason, setReason] = useState("");
  const [ttl, setTtl] = useState(86400);
  const loss = action === "loss-acceptance";
  const revs = useMappingRevisions(mid, !!mid && loss);
  const versions = useVersions(mid, !!mid && !loss);
  const targets: Json[] = (loss ? (revs.data ?? []).filter((r: Json) => r.ok) : (versions.data ?? []).filter((v: Json) => !v.revokedAt)).slice().reverse();
  const { create, send } = useCreate(projectId, onCreated);
  return (
    <form onSubmit={(e) => { e.preventDefault(); send({ action, targetId: target, reason: reason.trim(), ttlSeconds: ttl }); }}>
      <fieldset disabled={disabled} className="grid-form">
        <legend className="sr-only">{t("approvals.newTitle")}</legend>
        <label>{t("approvals.action")}<select value={action} onChange={(e) => { setAction(e.target.value); setTarget(""); }}>{ACTIONS.map((a) => <option key={a} value={a}>{t(`approvals.actions.${a}`)}</option>)}</select></label>
        <p className="why">{t(`approvals.actionHelp.${action}`)}</p>
        <div className="row">
          <label>{t("approvals.mapping")}<select required value={mid} onChange={(e) => { setMid(e.target.value); setTarget(""); }}><option value="">—</option>{(mappings.data ?? []).map((m: Json) => <option key={m.id} value={m.id}>{m.name}</option>)}</select></label>
          <label>{t(loss ? "approvals.targetRevision" : "approvals.targetVersion")}<select required value={target} onChange={(e) => setTarget(e.target.value)} disabled={!mid}><option value="">—</option>{targets.map((x) => <option key={x.id} value={x.id}>{t("schema.revision")} {x.revision}</option>)}</select></label>
        </div>
        <ReasonAndLifetime {...{ reason, setReason, ttl, setTtl }} />
        <div><button type="submit" disabled={create.isPending || !target || !reason.trim()}>{t("approvals.send")}</button></div>
      </fieldset>
      <Refusal error={create.error ?? mappings.error ?? revs.error ?? versions.error} />
    </form>
  );
}
