"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useEffect, useState } from "react";
import { api, token } from "@/lib/api";
import { isTerminal } from "@/lib/jobs";
import { displayVerdict } from "@/lib/verdict";
import { useI18n } from "@/lib/i18n";
import { keys, useAction, useCapabilities, useJob, useVerdictContext, useVersion } from "@/lib/queries";
import { ErrorBox, Loading, verdictLabel, VerdictReason } from "../../ui";
import { ObligationGroups, ProfilePanel, ProofFragment, StatusSummary } from "../../components/Obligations";
import { Artifacts, SyntheticTest } from "../../components/Adapter";
import { Repairs } from "../../components/Witness";

type Json = Record<string, any>;

/** Live per-obligation progress over SSE (personal mode; team tokens use polling only). */
function useLiveProgress(id: string, done: boolean) {
  const [live, setLive] = useState<Record<string, string>>({});
  const [total, setTotal] = useState<number | null>(null);
  useEffect(() => {
    if (done || token()) return;
    const es = new EventSource(`/api/v1/verification-jobs/${id}/events`);
    es.addEventListener("obligation", (ev) => {
      try {
        const d = JSON.parse((ev as MessageEvent).data);
        setLive((l) => ({ ...l, [d.obligation]: d.status }));
        if (typeof d.total === "number") setTotal(d.total);
      } catch { /* a malformed event only loses progress display */ }
    });
    es.addEventListener("end", () => es.close());
    es.onerror = () => es.close();
    return () => es.close();
  }, [id, done]);
  return { live, total };
}

export default function Job() {
  const { id } = useParams<{ id: string }>();
  const router = useRouter();
  const { t } = useI18n();
  const q = useJob(id);
  const caps = useCapabilities();
  const ctx = useVerdictContext();
  const job: Json | undefined = q.data;
  const { live, total } = useLiveProgress(id, !!job && isTerminal(job));
  const versionId: string | undefined = job?.input?.versionIds?.[0] ?? job?.input?.versionId;
  const version = useVersion(versionId);
  const cancel = useAction(() => api("POST", `/v1/verification-jobs/${id}/cancel`), () => [keys.job(id)]);
  const reverify = useAction((vid: string) => api("POST", `/v1/mapping-versions/${vid}/verification-jobs`, {}), (vid) => [keys.versionJobs(vid)]);
  const test = useAction((b: { vid: string; body: Json }) => api("POST", `/v1/mapping-versions/${b.vid}/test`, b.body));

  if (!job) return <><ErrorBox error={q.error} />{!q.error && <Loading />}</>;
  const report = job.result?.report;
  const results: Json[] = report?.results ?? [];
  const v = displayVerdict(job, ctx);
  const narrowed: string[] = report?.narrowedScope ?? [];
  const liveIds = Object.keys(live);
  const strip = results.length ? results.map((r) => ({ id: r.id, s: r.status })) : liveIds.map((k) => ({ id: k, s: live[k] }));
  const running = !isTerminal(job);
  const progress = running
    ? job.state === "queued" ? t("job.waiting") : t("job.progress", { done: liveIds.length, total: total ?? "?" })
    : t("job.finished", { state: t(`jobState.${job.state}`) });

  return (
    // A stale result is history: its proved rows lose the proved colour too.
    <div className={v.kind === "stale" ? "stale-results" : undefined}>
      {version.data?.mappingId && <p><Link href={`/mappings/${version.data.mappingId}`}>{t("job.backToMapping")}</Link></p>}
      <h1>{job.kind === "compile" ? t("job.compileTitle") : t("job.title")} <span className="mono muted h1-id">{job.id}</span></h1>
      <ErrorBox error={q.error ?? cancel.error ?? reverify.error} />
      <p className="muted" role="status" aria-live="polite">{progress}</p>
      {job.kind === "verification" && (
        <section aria-labelledby="verdict-h">
          <h2 id="verdict-h" className="sr-only">{t("job.verdict")}</h2>
          <p className={`verdict ${v.className}`} data-verdict={v.kind}>{verdictLabel(t, v)}</p>
          {(v.kind === "stale" || v.kind === "not-gate-eligible") && (
            <div className="scope" role="note">
              <strong>{v.kind === "stale" ? t("job.staleHelp") : t("job.notEligibleHelp")}</strong>{" "}
              <VerdictReason v={v} />
              {v.recorded && <div className="muted">{t("job.recorded", { verdict: t(`verdict.${v.recorded}`) })}</div>}
              {v.kind === "stale" && versionId && (
                <div style={{ marginTop: 8 }}>
                  <button onClick={() => reverify.mutate(versionId, { onSuccess: (j: Json) => router.push(`/jobs/${j.id}`) })} disabled={reverify.isPending}>{t("job.reverify")}</button>
                </div>
              )}
            </div>
          )}
          {narrowed.length > 0 && (
            <div className="scope" role="note">
              <strong>{t("job.narrowedScope")}</strong>
              <ul>{narrowed.map((n, i) => <li key={i}><code>{n}</code></li>)}</ul>
              <span className="muted">{t("job.narrowedScopeHelp")}</span>
            </div>
          )}
          {/* Decorative overview; the same information is in the summary and the tables below. */}
          <div className="strip" aria-hidden="true">
            {strip.map((x) => <span key={x.id} className={`s-${x.s}`} />)}
            {strip.length === 0 && <span className="s-pending" style={{ flex: 1 }} />}
          </div>
          <StatusSummary results={results} live={live} />
          <p className="muted small">{t("status.help")}</p>
        </section>
      )}
      {running && (
        <button className="quiet" onClick={() => cancel.mutate(undefined)} disabled={cancel.isPending}>{t("job.cancel")}</button>
      )}
      {job.error && <div className="error" role="alert">{job.error.code}: {job.error.message}</div>}
      {results.length > 0 && (
        <>
          <h2>{t("job.obligations")}</h2>
          <ObligationGroups jobId={job.id} results={results} />
          {report.assumptions?.length > 0 && (<><h3>{t("job.assumptions")}</h3><ul>{report.assumptions.map((a: string, i: number) => <li key={i}>{a}</li>)}</ul></>)}
          <ProfilePanel profile={report.profile} def={caps.data?.defaultProfile} />
          <ProofFragment caps={caps.data} />
          <p className="muted">{t("job.solver")}: {report.solver ? `${report.solver.name} ${report.solver.version} (${report.solver.mode})` : t("job.noSolver")}</p>
          <Repairs repairs={job.result?.repairs ?? []} />
        </>
      )}
      {job.kind === "compile" && job.result && <Artifacts job={job} />}
      {job.kind === "compile" && versionId && (
        <SyntheticTest versionId={versionId} run={(body) => test.mutateAsync({ vid: versionId, body })} />
      )}
    </div>
  );
}
