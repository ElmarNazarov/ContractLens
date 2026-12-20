"use client";
// Approval history of a mapping: who approved each version, what it weakened and who
// reviewed that, and the revocation of an approval with its reason (CL-FR-10, CL-NFR-17).
import { api } from "@/lib/api";
import { can, type Caller } from "@/lib/access";
import { useI18n } from "@/lib/i18n";
import { keys } from "@/lib/queries";
import { useGovAction } from "@/lib/queries.gov";
import { ErrorBox } from "../../ui";
import { ConfirmButton, RecordedWeakenings, StateBadge, When } from "./shared";

type Json = Record<string, any>;

export function VersionHistory({ mappingId, versions, caller }: { mappingId: string; versions: Json[]; caller: Caller }) {
  const { t } = useI18n();
  const revoke = useGovAction((v: { id: string; reason: string }) => api("POST", `/v1/mapping-versions/${v.id}/revoke`, { reason: v.reason }), (v) => [keys.versions(mappingId), ["version", v.id]]);
  const allowed = can(caller, "approve") !== "no";
  if (versions.length === 0) return <p className="muted">{t("mapping.noVersions")}</p>;
  return (
    <>
      <ErrorBox error={revoke.error} />
      {versions.slice().reverse().map((v) => (
        <article key={v.id} className="version" aria-label={t("approvals.versionOf", { n: v.revision })}>
          <h3>{t("schema.revision")} {v.revision} <StateBadge s={v.revokedAt ? "revoked" : "active"} /></h3>
          <dl className="facts small">
            <dt>{t("mapping.approvedBy")}</dt><dd><code>{v.approvedBy}</code> · <When ms={v.approvedAt} /></dd>
            {v.revisionAuthor && <><dt>{t("approvals.author")}</dt><dd><code>{v.revisionAuthor}</code></dd></>}
            {v.domainReview && <><dt>{t("approvals.domainReview")}</dt><dd><code>{v.domainReview.by}</code></dd></>}
            {v.note && <><dt>{t("approvals.note")}</dt><dd>{v.note}</dd></>}
            {v.revokedAt && <><dt>{t("approvals.revokedBy")}</dt><dd><code>{v.revokedBy}</code> · <When ms={v.revokedAt} /></dd><dt>{t("approvals.reason")}</dt><dd>{v.revokeReason}</dd></>}
          </dl>
          {(v.weakenings ?? []).length > 0 && <details><summary className="small">{t("approvals.acceptedWeakenings", { n: v.weakenings.length })}</summary><RecordedWeakenings items={v.weakenings} label={t("approvals.weakenings")} /></details>}
          {!v.revokedAt && (
            <>
              <ConfirmButton danger label={<>{t("approvals.revoke")}<span className="sr-only"> {t("schema.revision")} {v.revision}</span></>} confirm={t("approvals.revoke")} text={t("approvals.revokeText")} reasonLabel={t("approvals.reasonRequired")}
                busy={revoke.isPending} disabled={!allowed} describedBy={allowed ? undefined : `rv-${v.id}`} onConfirm={(reason) => revoke.mutate({ id: v.id, reason })} />
              {!allowed && <p className="why" id={`rv-${v.id}`}>{t("approvals.needApprover")}</p>}
            </>
          )}
        </article>
      ))}
    </>
  );
}
