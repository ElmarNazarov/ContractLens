"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useState } from "react";
import { can } from "@/lib/access";
import { approvedBase, weakenings } from "@/lib/contract";
import { useI18n } from "@/lib/i18n";
import { useMapping, useMappingRevisions, useVersions } from "@/lib/queries";
import { usePolicyContext } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../../ui";
import { ContractEditor } from "../../../components/gov/ContractEditor";
import { LossAcceptanceForm } from "../../../components/gov/RequestForm";
import { VersionHistory } from "../../../components/gov/Versions";
import { Reviewers } from "../../../components/gov/shared";

type Json = Record<string, any>;

export default function ContractPage() {
  const { id } = useParams<{ id: string }>();
  const router = useRouter();
  const { t } = useI18n();
  const m = useMapping(id);
  const revs = useMappingRevisions(id);
  const versions = useVersions(id);
  const { caller, project, policy } = usePolicyContext(m.data?.projectId);
  const [rid, setRid] = useState<string | null>(null);
  const [lastSaved, setSaved] = useState<{ id: string; asIntended: boolean } | null>(null);

  if (!m.data || !revs.data || !versions.data) return <><ErrorBox error={m.error ?? revs.error ?? versions.error} />{!(m.error ?? revs.error ?? versions.error) && <Loading />}</>;
  const list: Json[] = revs.data;
  const revision = list.find((r) => r.id === rid) ?? list.at(-1);
  const saved = lastSaved?.id === revision?.id ? lastSaved : null;
  const approved = approvedBase(versions.data);
  const approvedSpec: Json | null = approved ? (list.find((r) => r.id === approved.revisionId)?.spec ?? null) : null;
  const asks = revision?.spec && !versions.data.some((v: Json) => v.revisionId === revision.id) ? weakenings(approvedSpec, revision.spec) : [];
  return (
    <>
      <p><Link href={`/mappings/${id}`}>{t("policy.backToMapping")}</Link> · <Link href={`/projects/${m.data.projectId}/approvals`}>{t("policy.nav.approvals")}</Link></p>
      <h1>{t("policy.contractOf", { name: m.data.name })}</h1>
      <p className="muted">{t("policy.contractIntro")}</p>
      {!revision?.spec || (approved && !approvedSpec) ? <p className="error" role="alert">{t("policy.noSpec")}</p> : (
        <>
          <div className="row">
            <label>{t("policy.startFrom")}
              <select value={revision.id} onChange={(e) => { setRid(e.target.value); setSaved(null); }}>
                {list.slice().reverse().map((r) => <option key={r.id} value={r.id}>{t("schema.revision")} {r.revision}{approved?.revisionId === r.id ? ` (${t("approvals.state.approved")})` : ""}</option>)}
              </select>
            </label>
            <span className="muted">{t("policy.mode")}: <code>{revision.spec.mode}</code></span>
          </div>
          {saved && (
            <div className={saved.asIntended ? "panel" : "error"} role="status">
              <strong>{t(saved.asIntended ? "policy.savedAs" : "policy.savedDiffers", { n: revision.revision })}</strong> {!revision.ok && t("policy.savedWithErrors")}
            </div>
          )}
          {asks.length > 0 && revision.ok && (
            <section className="scope" aria-labelledby="review-h">
              <h2 id="review-h" className="first">{t("policy.reviewNeeded", { n: revision.revision })}</h2>
              <p>{t("policy.reviewNeededText", { n: asks.length })}</p>
              <Reviewers project={project} policy={policy} author={revision.createdBy} />
              {can(caller, "write") === "no" ? <p className="why">{t("policy.needWriter")}</p>
                : <details open={!!saved}><summary>{t("policy.requestReview")}</summary><LossAcceptanceForm projectId={m.data.projectId} revisionId={revision.id} onCreated={(r) => router.push(`/approvals/${r.id}`)} /></details>}
            </section>
          )}
          <ContractEditor key={revision.id} mapping={m.data} revision={revision} approved={approved} approvedSpec={approvedSpec} canWrite={can(caller, "write") !== "no"}
            onSaved={(r, asIntended) => { setRid(r.id); setSaved({ id: r.id, asIntended }); }} />
        </>
      )}
      <section className="section" aria-labelledby="history-h">
        <h2 id="history-h">{t("approvals.history")}</h2>
        <VersionHistory mappingId={id} versions={versions.data} caller={caller} />
      </section>
    </>
  );
}
