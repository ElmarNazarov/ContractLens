"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useState } from "react";
import { can } from "@/lib/access";
import { hasKey, useI18n } from "@/lib/i18n";
import { useApprovals, usePolicyContext } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../../ui";
import { RequestForm } from "../../../components/gov/RequestForm";
import { ProjectNav, StateBadge, When } from "../../../components/gov/shared";

type Json = Record<string, any>;
const FILTERS = ["all", "pending", "approved", "denied", "expired"];

export default function Approvals() {
  const { id } = useParams<{ id: string }>();
  const router = useRouter();
  const { t } = useI18n();
  const { caller, project, policy, error } = usePolicyContext(id);
  const requests = useApprovals(id);
  const [filter, setFilter] = useState("all");
  const all: Json[] = (requests.data ?? []).slice().reverse();
  const shown = all.filter((r) => filter === "all" || r.state === filter);
  const mayWrite = can(caller, "write") !== "no";
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project?.name ?? t("approvals.title")}</h1>
      <ProjectNav projectId={id} />
      <ErrorBox error={requests.error ?? error} />
      <h2 className="first">{t("approvals.title")}</h2>
      <p className="muted">{t("approvals.intro")}</p>
      {policy && <p className="small">{t(policy.allowSelfApproval ? "approvals.selfAllowed" : "approvals.selfForbidden")} {policy.strictGate && t("approvals.strictOn")}</p>}
      {!requests.data ? (!requests.error && <Loading />) : all.length === 0 ? <p className="muted">{t("approvals.empty")}</p> : (
        <>
          <label style={{ display: "inline-flex" }}>{t("approvals.filter")}<select value={filter} onChange={(e) => setFilter(e.target.value)}>{FILTERS.map((f) => <option key={f} value={f}>{f === "all" ? t("approvals.all") : t(`approvals.state.${f}`)} ({f === "all" ? all.length : all.filter((r) => r.state === f).length})</option>)}</select></label>
          <table className="stack" style={{ marginTop: 10 }}>
            <thead><tr>{["approvals.action", "approvals.stateLabel", "approvals.requestedBy", "approvals.reason", "approvals.expires"].map((k) => <th key={k} scope="col">{t(k)}</th>)}</tr></thead>
            <tbody>
              {shown.map((r) => (
                <tr key={r.id}>
                  <th scope="row"><Link href={`/approvals/${r.id}`}>{hasKey(`approvals.actions.${r.action}`) ? t(`approvals.actions.${r.action}`) : r.action}<span className="sr-only"> {r.id}</span></Link></th>
                  <td><StateBadge s={r.state} /></td>
                  <td data-label={t("approvals.requestedBy")}><code>{r.requestedBy}</code></td>
                  <td>{r.reason ?? "—"}</td>
                  <td data-label={t("approvals.expires")}><When ms={r.expiresAt} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      <section className="section">
        <h2>{t("approvals.newTitle")}</h2>
        {!mayWrite && <p className="why">{t("policy.needWriter")}</p>}
        <RequestForm projectId={id} disabled={!mayWrite} onCreated={(r) => router.push(`/approvals/${r.id}`)} />
      </section>
    </>
  );
}
