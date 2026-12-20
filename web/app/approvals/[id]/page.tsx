"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useState } from "react";
import { approveBlock, can, type Caller } from "@/lib/access";
import { api } from "@/lib/api";
import { approvedBase, contractDiff } from "@/lib/contract";
import { hasKey, useI18n } from "@/lib/i18n";
import { keys, useMapping, useMappingRevisions, useVersion, useVersions } from "@/lib/queries";
import { govKeys, useApproval, useGovAction, usePolicyContext, useRevisionOwner } from "@/lib/queries.gov";
import { CopyButton, ErrorBox, Loading } from "../../ui";
import { ChangeList, ConfirmButton, RecordedWeakenings, Refusal, Reviewers, StateBadge, When } from "../../components/gov/shared";

type Json = Record<string, any>;

/** Approve or reject a pending request; the server decides who may. */
function Decision({ r, block, mayDeny, pid }: { r: Json; block: string | null; mayDeny: boolean; pid: string }) {
  const { t } = useI18n();
  const [note, setNote] = useState("");
  const decide = useGovAction((to: "approve" | "deny") => api("POST", `/v1/approval-requests/${r.id}/${to}`, note.trim() ? { note: note.trim() } : {}), () => [govKeys.approval(r.id), govKeys.approvals(pid)]);
  return (
    <form className="panel grid-form" onSubmit={(e) => e.preventDefault()}>
      <label>{t("approvals.decisionNote")}<textarea className="short" value={note} onChange={(e) => setNote(e.target.value)} maxLength={2000} aria-describedby="note-help" /></label>
      <p className="why" id="note-help">{t("approvals.noteHelp")}</p>
      <div className="row">
        <button type="button" disabled={!!block || decide.isPending} aria-describedby={block ? "approve-why" : undefined} onClick={() => decide.mutate("approve")}>{t("approvals.approve")}</button>
        <button type="button" className="danger" disabled={!mayDeny || !note.trim() || decide.isPending} aria-describedby="note-help" onClick={() => decide.mutate("deny")}>{t("approvals.reject")}</button>
      </div>
      {block && <p id="approve-why" role="note" className="marker">{t(block)}</p>}
      <Refusal error={decide.error} />
    </form>
  );
}

/** Approve the revision itself, citing the accepted weakenings. */
function UseAcceptance({ r, mappingId, caller }: { r: Json; mappingId: string; caller: Caller }) {
  const { t } = useI18n();
  const approve = useGovAction(() => api("POST", `/v1/mappings/${mappingId}/approve`, { revisionId: r.targetId, approvalRequestId: r.id }), () => [keys.versions(mappingId)]);
  const allowed = can(caller, "approve") !== "no";
  return (
    <div className="panel">
      <p>{t("approvals.useLoss")}</p>
      <button type="button" disabled={!allowed || approve.isPending} aria-describedby={allowed ? undefined : "use-why"} onClick={() => approve.mutate(undefined)}>{t("mapping.approve")}</button>
      {!allowed && <p className="why" id="use-why">{t("approvals.needApprover")}</p>}
      <Refusal error={approve.error} />
    </div>
  );
}

export default function ApprovalRequest() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const request = useApproval(id);
  const r: Json | undefined = request.data;
  const pid: string | undefined = r?.projectId;
  const { caller, project, policy, error } = usePolicyContext(pid);
  const isLoss = r?.targetKind === "mapping_revision";
  const owner = useRevisionOwner(isLoss ? pid : undefined, isLoss ? r?.targetId : undefined);
  const target = useVersion(r && !isLoss ? r.targetId : null);
  const mid: string = (isLoss ? owner.data : target.data?.mappingId) ?? "";
  const mapping = useMapping(mid, !!mid);
  const revs = useMappingRevisions(mid, !!mid);
  const versions = useVersions(mid, !!mid);

  if (!r) return <><ErrorBox error={request.error} />{!request.error && <Loading />}</>;
  const list: Json[] = revs.data ?? [];
  const all: Json[] = versions.data ?? [];
  const revId = isLoss ? r.targetId : target.data?.revisionId;
  const rev = list.find((x) => x.id === revId);
  const approvedAs = all.find((v) => v.revisionId === revId);
  // A version is compared with the one it replaced; a revision with the approved one.
  const base = approvedAs ? all.find((v) => v.id === approvedAs.baseVersionId) : approvedBase(all);
  const baseSpec: Json | null = base ? (list.find((x) => x.id === base.revisionId)?.spec ?? null) : null;
  const ready = !!rev?.spec && !!versions.data && (!base || !!baseSpec);
  const diff = ready ? contractDiff(baseSpec, rev!.spec) : null;
  const author: string | undefined = rev?.createdBy ?? target.data?.revisionAuthor;
  const name = hasKey(`approvals.actions.${r.action}`) ? t(`approvals.actions.${r.action}`) : r.action;
  return (
    <>
      <p><Link href={`/projects/${pid}/approvals`}>{t("approvals.backToList")}</Link></p>
      <h1>{name}</h1>
      <ErrorBox error={request.error ?? error ?? owner.error ?? target.error ?? mapping.error ?? revs.error ?? versions.error} />
      <dl className="facts">
        <dt>{t("approvals.stateLabel")}</dt><dd><StateBadge s={r.state} /></dd>
        <dt>{t("approvals.target")}</dt><dd>{mid ? <Link href={`/mappings/${mid}/contract`}>{mapping.data?.name ?? mid}</Link> : owner.isLoading || target.isLoading ? "…" : <code>{r.targetId}</code>}{rev && <> · {t("schema.revision")} {rev.revision}</>}</dd>
        <dt>{t("approvals.digest")}</dt><dd><code>{r.targetDigest}</code> <CopyButton text={String(r.targetDigest)} label={t("approvals.digest")} /></dd>
        <dt>{t("approvals.requestedBy")}</dt><dd><code>{r.requestedBy}</code> · <When ms={r.createdAt} /></dd>
        {author && <><dt>{t("approvals.author")}</dt><dd><code>{author}</code></dd></>}
        <dt>{t("approvals.reason")}</dt><dd>{r.reason ?? "—"}</dd>
        <dt>{t("approvals.expires")}</dt><dd><When ms={r.expiresAt} /></dd>
        {r.approvedBy && <><dt>{t("mapping.approvedBy")}</dt><dd><code>{r.approvedBy}</code> · <When ms={r.approvedAt} /></dd></>}
        {r.deniedBy && <><dt>{t("approvals.rejectedBy")}</dt><dd><code>{r.deniedBy}</code> · <When ms={r.deniedAt} /></dd></>}
        {r.decisionNote && <><dt>{t("approvals.note")}</dt><dd>{r.decisionNote}</dd></>}
      </dl>

      <div className="split">
        <section aria-labelledby="diff-h">
          {(r.weakenings ?? []).length > 0 && <><h2 className="first">{t("approvals.recordedTitle")}</h2><p className="muted small">{t("approvals.recordedHelp")}</p><RecordedWeakenings items={r.weakenings} label={t("approvals.recordedTitle")} /></>}
          <h2 id="diff-h" className={(r.weakenings ?? []).length ? undefined : "first"}>{t("approvals.diffTitle")}</h2>
          {diff ? (
            <>
              <p className="muted small">{base ? t("policy.comparedWith", { n: base.revision }) : t("policy.neverApproved")}</p>
              <ChangeList changes={diff} label={t("approvals.diffTitle")} />
            </>
          ) : revs.isLoading || versions.isLoading || owner.isLoading || target.isLoading ? <Loading /> : <p className="marker">{t("approvals.noDiff")}</p>}
        </section>
        <section aria-labelledby="decide-h">
          <h2 id="decide-h" className="first">{t("approvals.decision")}</h2>
          {r.state === "pending" && (
            <>
              <p className="small">{t(isLoss ? "approvals.dutyLoss" : policy?.allowSelfApproval ? "approvals.selfAllowed" : "approvals.selfForbidden")}</p>
              {isLoss && <Reviewers project={project} policy={policy} author={author} requester={r.requestedBy} />}
              {!isLoss && <p className="scope" role="note">{t("approvals.unverifiedWarning")}</p>}
              <Decision r={r} pid={pid!} block={approveBlock(caller, r, policy, author)} mayDeny={can(caller, "approve") !== "no"} />
            </>
          )}
          {r.state === "approved" && (
            <>
              {isLoss ? (approvedAs ? <p className="panel" role="status">{t("approvals.revisionApproved")}</p> : mid && <UseAcceptance r={r} mappingId={mid} caller={caller} />)
                : <p>{t("approvals.useExport")} <code>{r.id}</code> <CopyButton text={r.id} label={t("approvals.requestId")} /></p>}
              <p className="muted small">{t("approvals.cannotWithdraw")}</p>
            </>
          )}
          {r.state === "denied" && <p>{t("approvals.deniedText")}</p>}
          {r.state === "expired" && <p>{t("approvals.expiredText")}</p>}
          {approvedAs && !approvedAs.revokedAt && <RevokeVersion v={approvedAs} mappingId={mid} allowed={can(caller, "approve") !== "no"} />}
          {approvedAs?.revokedAt && <p><StateBadge s="revoked" /> <code>{approvedAs.revokedBy}</code>: {approvedAs.revokeReason}</p>}
        </section>
      </div>
    </>
  );
}

function RevokeVersion({ v, mappingId, allowed }: { v: Json; mappingId: string; allowed: boolean }) {
  const { t } = useI18n();
  const revoke = useGovAction((reason: string) => api("POST", `/v1/mapping-versions/${v.id}/revoke`, { reason }), () => [keys.versions(mappingId), ["version", v.id]]);
  return (
    <>
      <h3>{t("approvals.revokeTitle")}</h3>
      <ConfirmButton danger label={t("approvals.revoke")} confirm={t("approvals.revoke")} text={t("approvals.revokeText")} reasonLabel={t("approvals.reasonRequired")} disabled={!allowed} describedBy={allowed ? undefined : "revoke-why"} busy={revoke.isPending} onConfirm={(reason) => revoke.mutate(reason)} />
      {!allowed && <p className="why" id="revoke-why">{t("approvals.needApprover")}</p>}
      <ErrorBox error={revoke.error} />
    </>
  );
}
