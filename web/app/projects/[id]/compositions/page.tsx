"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { CompositionForm } from "@/app/components/Composition";
import { Pager, usePage } from "@/app/components/Pager";
import { ProjectNav } from "@/app/components/gov/shared";
import { ErrorBox, Loading, VerdictBadge } from "@/app/ui";
import "@/app/flow.css";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { flowKeys, useCompositions, useProjectVersions } from "@/lib/queries.flow";
import { useAction, useJobDetails, useProject, useVerdictContext } from "@/lib/queries";
import { displayVerdict } from "@/lib/verdict";

type Json = Record<string, any>;

export default function Compositions() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const router = useRouter();
  const project = useProject(id);
  const versions = useProjectVersions(id);
  const compositions = useCompositions(id);
  const ctx = useVerdictContext();
  // The API lists oldest first.
  const list = usePage<Json>((compositions.data ?? []).slice().reverse(), 10);
  const jobs = useJobDetails(list.rows.map((c) => c.verificationJobId));
  const create = useAction((b: Json) => api("POST", `/v1/projects/${id}/compositions`, b), () => [flowKeys.compositions(id)]);
  const open = (r: Json) => router.push(`/compositions/${r.composition.id}`);
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project.data?.name ?? t("compose.title")}</h1>
      <ProjectNav projectId={id} />
      <h2 className="first">{t("compose.title")}</h2>
      <p className="muted">{t("compose.help")}</p>
      <ErrorBox error={project.error ?? versions.error ?? compositions.error} />
      <section aria-labelledby="compose-new">
        <h2 id="compose-new">{t("compose.new")}</h2>
        {!versions.ready && !versions.error && <Loading />}
        {versions.ready && (versions.mappings.some((m) => m.versions.length > 0)
          ? <CompositionForm mappings={versions.mappings} busy={create.isPending} error={create.error} onCreate={(b) => create.mutate(b, { onSuccess: open })} />
          : <p className="muted">{t("compose.noVersions")}</p>)}
      </section>
      <section aria-labelledby="compose-list">
        <h2 id="compose-list">{t("compose.list")}</h2>
        {compositions.data?.length === 0 && <p className="muted">{t("compose.empty")}</p>}
        <ul className="list">
          {list.rows.map((c, i) => (
            <li key={c.id}>
              <span><Link href={`/compositions/${c.id}`}>{c.name}</Link> <span className="muted small">{t("compose.hopCount", { n: c.stages?.length ?? 0 })}</span></span>
              {jobs[i]?.data && <VerdictBadge v={displayVerdict(jobs[i].data, ctx)} />}
            </li>
          ))}
        </ul>
        <Pager {...list} label={t("compose.list")} />
      </section>
    </>
  );
}
