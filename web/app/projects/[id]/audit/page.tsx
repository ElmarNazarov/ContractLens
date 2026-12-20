"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useState } from "react";
import { can } from "@/lib/access";
import { download } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { stringify } from "@/lib/json";
import { useAudit, useGovAction, usePolicyContext } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../../ui";
import { ProjectNav, When } from "../../../components/gov/shared";

type Json = Record<string, any>;

export default function Audit() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const { caller, project, policy, error } = usePolicyContext(id);
  const manage = can(caller, "manage");
  const audit = useAudit(id, !!project && manage !== "no");
  const [filter, setFilter] = useState("");
  const exportAll = useGovAction(() => download(`/v1/projects/${id}/audit/export`, `${id}-audit.ndjson`));
  const events: Json[] = (audit.data?.pages ?? []).flatMap((p) => p.items);
  const q = filter.trim().toLowerCase();
  const shown = events.filter((e) => !q || `${e.action} ${e.principal} ${e.target}`.toLowerCase().includes(q));
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project?.name ?? t("audit.title")}</h1>
      <ProjectNav projectId={id} />
      <ErrorBox error={error} />
      <h2 className="first">{t("audit.title")}</h2>
      <p className="muted">{t("audit.intro", { days: policy?.retention?.auditDays ?? "…" })}</p>
      {manage === "no" ? <p className="marker" role="note">{t("audit.needManager")}</p> : (
        <>
          <div className="row">
            <label>{t("audit.filter")}<input type="search" value={filter} onChange={(e) => setFilter(e.target.value)} /></label>
            <button type="button" className="quiet" disabled={exportAll.isPending} onClick={() => exportAll.mutate(undefined)}>{t("audit.export")}</button>
          </div>
          <p className="why">{t("audit.exportHelp")}</p>
          <ErrorBox error={audit.error ?? exportAll.error} />
          {!audit.data ? (!audit.error && <Loading />) : (
            <>
              <p role="status" className="small">{t(audit.hasNextPage ? "audit.loadedMore" : "audit.loadedAll", { n: events.length, shown: shown.length })}</p>
              <table className="stack">
                <thead><tr>{["audit.at", "audit.who", "audit.action", "audit.target", "audit.details"].map((k) => <th key={k} scope="col">{t(k)}</th>)}</tr></thead>
                <tbody>{shown.map((e) => <tr key={e.id}><td><When ms={e.at} /></td><td><code>{e.principal}</code></td><th scope="row"><code>{e.action}</code></th><td><code className="break">{e.target}</code></td><td className="details-json"><code>{stringify(e.details ?? {})}</code></td></tr>)}</tbody>
              </table>
              {audit.hasNextPage && <button type="button" className="quiet" style={{ marginTop: 12 }} disabled={audit.isFetchingNextPage} onClick={() => audit.fetchNextPage()}>{t("audit.more")}</button>}
            </>
          )}
        </>
      )}
    </>
  );
}
