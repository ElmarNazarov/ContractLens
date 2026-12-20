"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useState } from "react";
import { Pager, usePage } from "@/app/components/Pager";
import { ProjectNav } from "@/app/components/gov/shared";
import { ErrorBox, Loading } from "@/app/ui";
import "@/app/flow.css";
import { api } from "@/lib/api";
import { defaultPair, driftTotals } from "@/lib/drift";
import { useI18n } from "@/lib/i18n";
import { flowKeys, useDriftChecks, useProjectRevisions } from "@/lib/queries.flow";
import { useAction, useProject } from "@/lib/queries";

type Json = Record<string, any>;
type Schema = ReturnType<typeof useProjectRevisions>["schemas"][number];

function StartForm({ projectId, schemas }: { projectId: string; schemas: Schema[] }) {
  const { t } = useI18n();
  const router = useRouter();
  const able = schemas.filter((s) => s.revisions.length > 1);
  const [schemaId, setSchema] = useState<string | null>(null);
  const [from, setFrom] = useState<string | null>(null);
  const [to, setTo] = useState<string | null>(null);
  // A drift check marks jobs stale, so cached jobs and job lists are read again.
  const run = useAction(
    (b: Json) => api("POST", `/v1/projects/${projectId}/drift-checks`, b),
    () => [flowKeys.driftChecks(projectId), ["versionJobs"], ["job"]],
  );
  if (able.length === 0) return <p className="muted">{t("drift.noPair")}</p>;
  const schema = able.find((s) => s.id === schemaId) ?? able[0];
  const pair = defaultPair(schema.revisions)!;
  const a = from ?? pair.from;
  const b = to ?? pair.to;
  const revisions = (label: string, value: string, set: (v: string) => void) => (
    <label>{label}
      <select value={value} onChange={(e) => set(e.target.value)} aria-describedby={a === b ? "drift-same" : undefined}>
        {schema.revisions.slice().reverse().map((r) => <option key={r.id} value={r.id}>{t("schema.revision")} {r.revision}</option>)}
      </select>
    </label>
  );
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (a !== b) run.mutate({ fromRevisionId: a, toRevisionId: b }, { onSuccess: (d: Json) => router.push(`/drift/${d.id}`) });
  };
  return (
    <form className="grid-form" onSubmit={submit}>
      <div className="row">
        <label>{t("drift.schema")}
          <select value={schema.id} onChange={(e) => { setSchema(e.target.value); setFrom(null); setTo(null); }}>
            {able.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          </select>
        </label>
        {revisions(t("drift.from"), a, setFrom)}
        {revisions(t("drift.to"), b, setTo)}
        <button type="submit" disabled={run.isPending || a === b}>{t("drift.run")}</button>
      </div>
      {a === b && <p className="field-error" id="drift-same" role="status">{t("drift.sameRevision")}</p>}
      <ErrorBox error={run.error} />
    </form>
  );
}

export default function Drift() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const project = useProject(id);
  const revs = useProjectRevisions(id);
  const checks = useDriftChecks(id);
  // The API lists oldest first.
  const list = usePage<Json>((checks.data ?? []).slice().reverse(), 20);
  const name = (rid: string) => {
    for (const s of revs.schemas) for (const r of s.revisions) if (r.id === rid) return { schema: s.name, n: String(r.revision) };
    return null;
  };
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project.data?.name ?? t("drift.title")}</h1>
      <ProjectNav projectId={id} />
      <h2 className="first">{t("drift.title")}</h2>
      <p className="muted">{t("drift.help")}</p>
      <ErrorBox error={project.error ?? revs.error ?? checks.error} />
      <section aria-labelledby="drift-start">
        <h2 id="drift-start">{t("drift.start")}</h2>
        {revs.ready ? <StartForm projectId={id} schemas={revs.schemas} /> : !revs.error && <Loading />}
      </section>
      <section aria-labelledby="drift-list">
        <h2 id="drift-list">{t("drift.list")}</h2>
        {checks.data?.length === 0 && <p className="muted">{t("drift.empty")}</p>}
        <ul className="list">
          {list.rows.map((d) => {
            const [a, b] = [name(d.fromRevisionId), name(d.toRevisionId)];
            const n = driftTotals(d);
            return (
              <li key={d.id}>
                <Link href={`/drift/${d.id}`}>{a && b ? t("drift.pair", { schema: a.schema, from: a.n, to: b.n }) : d.id}<span className="sr-only"> {d.id}</span></Link>
                <span className={n.breaking ? "badge t-COUNTEREXAMPLE" : n.mappings ? "badge t-UNKNOWN" : "muted"}>
                  {n.mappings ? t("drift.listAffected", { n: n.mappings, breaking: n.breaking }) : t("drift.listNone")}
                </span>
              </li>
            );
          })}
        </ul>
        <Pager {...list} label={t("drift.list")} />
      </section>
    </>
  );
}
