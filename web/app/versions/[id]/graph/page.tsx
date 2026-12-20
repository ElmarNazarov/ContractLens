"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useMemo } from "react";
import { FieldGraph } from "@/app/components/FieldGraph";
import { ErrorBox, Loading, VerdictBadge } from "@/app/ui";
import "@/app/flow.css";
import { fieldGraph, pickJob } from "@/lib/fieldGraph";
import { useI18n } from "@/lib/i18n";
import { revocation } from "@/lib/listing";
import { useJobDetails, useMappingRevisions, usePlan, useSchemaRevision, useVerdictContext, useVersionJobs } from "@/lib/queries";
import { useVersionDocs } from "@/lib/queries.flow";
import { displayVerdict } from "@/lib/verdict";

type Json = Record<string, any>;

function Graph({ version }: { version: Json }) {
  const { t } = useI18n();
  const ctx = useVerdictContext();
  const revs = useMappingRevisions(version.mappingId);
  const source = useSchemaRevision(version.sourceSchemaRevisionId);
  const target = useSchemaRevision(version.targetSchemaRevisionId);
  const plan = usePlan(version.id, true);
  const jobs = useVersionJobs(version.id);
  const picked = jobs.data ? pickJob(jobs.data, ctx) : null;
  const [detail] = useJobDetails(picked ? [picked.id] : []);
  const job: Json | null = detail?.data ?? null;
  const error = revs.error ?? source.error ?? target.error ?? plan.error ?? jobs.error ?? detail?.error;
  const ready = !!revs.data && !!source.data && !!target.data && !!plan.data && !!jobs.data && (!picked || !!job);
  const spec: Json | undefined = (revs.data ?? []).find((r: Json) => r.id === version.revisionId)?.spec;
  const { toolchain, defaultMaxVectorItems } = ctx;
  const graph = useMemo(
    () => (ready && spec
      ? fieldGraph({ spec, source: source.data.ir, target: target.data.ir, plan: plan.data.obligations ?? [], job, ctx: { toolchain, defaultMaxVectorItems } })
      : null),
    [ready, spec, source.data, target.data, plan.data, job, toolchain, defaultMaxVectorItems],
  );
  const v = job ? displayVerdict(job, ctx) : null;
  const rv = revocation(version);
  return (
    <>
      {rv && <p className="scope" role="note"><strong>{t("mapping.revoked")}</strong> <span className="muted">{rv.by}: {rv.reason}</span></p>}
      <ErrorBox error={error} />
      {!ready && !error && <Loading />}
      {ready && !spec && <p className="scope" role="note">{t("graph.noSpec")}</p>}
      {graph && (
        <>
          {!job && <p className="scope" role="note">{t("graph.noJob")}</p>}
          {job && v && <p>{t("graph.basedOn")} <Link href={`/jobs/${job.id}`}><code>{job.id}</code></Link> <VerdictBadge v={v} /></p>}
          {v?.kind === "stale" && <p className="scope" role="note">{t("graph.staleJob")}</p>}
          <FieldGraph graph={graph} jobId={job?.id ?? null} />
        </>
      )}
    </>
  );
}

export default function VersionGraph() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const [version] = useVersionDocs([id]);
  const v = version.data;
  if (!v) return <><ErrorBox error={version.error} />{!version.error && <Loading />}</>;
  return (
    <>
      <p><Link href={`/mappings/${v.mappingId}`}>{t("job.backToMapping")}</Link></p>
      <h1>{t("graph.title")}: {v.mappingName}</h1>
      <p className="muted">{t("graph.revision", { n: v.revision })}. {t("graph.help")}</p>
      <Graph version={v} />
    </>
  );
}
