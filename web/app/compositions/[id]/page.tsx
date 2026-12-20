"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { Chain, LossList } from "@/app/components/Composition";
import { ObligationGroups, StatusSummary } from "@/app/components/Obligations";
import { ErrorBox, Loading, verdictLabel, VerdictReason } from "@/app/ui";
import "@/app/flow.css";
import { api } from "@/lib/api";
import { losses as lossesOf, nothingLost } from "@/lib/composition";
import { useI18n } from "@/lib/i18n";
import { isTerminal } from "@/lib/jobs";
import { flowKeys, useComposition, useVersionDocs } from "@/lib/queries.flow";
import { useAction, useJob, useVerdictContext } from "@/lib/queries";
import { displayVerdict } from "@/lib/verdict";

type Json = Record<string, any>;

function Result({ c }: { c: Json }) {
  const { t } = useI18n();
  const router = useRouter();
  const ctx = useVerdictContext();
  const stages: string[] = c.stages ?? [];
  const docs = useVersionDocs(stages);
  const versions = docs.map((d) => d.data);
  const q = useJob(c.verificationJobId);
  const job = q.data;
  const again = useAction(
    () => api("POST", `/v1/projects/${c.projectId}/compositions`, { name: c.name, stages }),
    () => [flowKeys.compositions(c.projectId)],
  );
  const report = job?.result?.report;
  const results: Json[] = report?.results ?? [];
  const v = job ? displayVerdict(job, ctx) : null;
  const stale = v?.kind === "stale";
  const found = lossesOf(results, stages.length);
  return (
    <div className={stale ? "stale-results" : undefined}>
      <p><Link href={`/projects/${c.projectId}/compositions`}>{t("compose.back")}</Link></p>
      <h1>{c.name} <span className="mono muted h1-id">{c.id}</span></h1>
      <ErrorBox error={q.error ?? again.error ?? docs.find((d) => d.error)?.error} />
      {!job && !q.error && <Loading />}
      {job && v && (
        <section aria-labelledby="verdict-h">
          <h2 id="verdict-h" className="sr-only">{t("job.verdict")}</h2>
          <p role="status" className="muted">{isTerminal(job) ? t("job.finished", { state: t(`jobState.${job.state}`) }) : t("compose.waiting")}</p>
          <p className={`verdict ${v.className}`} data-verdict={v.kind}>{verdictLabel(t, v)}</p>
          {(stale || v.kind === "not-gate-eligible") && (
            <div className="scope" role="note">
              <strong>{stale ? t("job.staleHelp") : t("job.notEligibleHelp")}</strong> <VerdictReason v={v} />
              {v.recorded && <div className="muted">{t("job.recorded", { verdict: t(`verdict.${v.recorded}`) })}</div>}
              <div style={{ marginTop: 8 }}>
                <button onClick={() => again.mutate(undefined, { onSuccess: (r: Json) => router.push(`/compositions/${r.composition.id}`) })} disabled={again.isPending}>{t("compose.again")}</button>
              </div>
            </div>
          )}
          {job.error && <div className="error" role="alert">{job.error.code}: {job.error.message}</div>}
          {report?.narrowedScope?.length > 0 && (
            <div className="scope" role="note">
              <strong>{t("job.narrowedScope")}</strong>
              <ul>{report.narrowedScope.map((n: string, i: number) => <li key={i}><code>{n}</code></li>)}</ul>
            </div>
          )}
          <p><Link href={`/jobs/${job.id}`}>{t("compose.job")}</Link></p>
        </section>
      )}
      {job && results.length > 0 && (
        <section aria-labelledby="loss-h">
          <h2 id="loss-h">{t("compose.lossTitle")}</h2>
          {stale && <p className="muted">{t("compose.lossStale")}</p>}
          {found.length > 0 && <LossList losses={found} stages={stages} versions={versions} jobId={job.id} />}
          {/* Only a current verified verdict lets the page say that nothing is lost. */}
          {found.length === 0 && !stale && <p>{v?.kind === "verified" && nothingLost(results) ? t("compose.lossNone") : t("compose.lossUndecided")}</p>}
        </section>
      )}
      <section aria-labelledby="chain-h">
        <h2 id="chain-h">{t("compose.chain")}</h2>
        {c.warnings?.length > 0 && (
          <div className="scope" role="note">
            <strong>{t("compose.warnings")}</strong>
            <ul>{c.warnings.map((w: string, i: number) => <li key={i} className="value">{w}</li>)}</ul>
          </div>
        )}
        <Chain stages={stages} versions={versions} losses={found} />
      </section>
      {job && results.length > 0 && (
        <section aria-labelledby="e2e-h">
          <h2 id="e2e-h">{t("compose.endToEnd")}</h2>
          <StatusSummary results={results} />
          <p className="muted small">{t("status.help")} {t("compose.stageNote")}</p>
          <ObligationGroups jobId={job.id} results={results} />
          {report.assumptions?.length > 0 && (<><h3>{t("job.assumptions")}</h3><ul>{report.assumptions.map((a: string, i: number) => <li key={i}>{a}</li>)}</ul></>)}
        </section>
      )}
    </div>
  );
}

export default function Composition() {
  const { id } = useParams<{ id: string }>();
  const c = useComposition(id);
  if (!c.data) return <><ErrorBox error={c.error} />{!c.error && <Loading />}</>;
  return <Result c={c.data} />;
}
