"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useState } from "react";
import { useI18n } from "@/lib/i18n";
import { useSchemaRevision, useSchemaRevisions, useSchemas } from "@/lib/queries";
import { usePolicyContext } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../../ui";
import { AnnotationReview } from "../../../components/gov/Annotations";
import { ProjectNav } from "../../../components/gov/shared";

type Json = Record<string, any>;

function SchemaSets({ schema, project, caller }: { schema: Json; project?: Json; caller: ReturnType<typeof usePolicyContext>["caller"] }) {
  const { t } = useI18n();
  const revs = useSchemaRevisions(schema.id);
  const [rid, setRid] = useState<string>(schema.latestRevisionId);
  const revision = useSchemaRevision(rid);
  return (
    <>
      <label style={{ display: "inline-flex" }}>{t("schema.revision")}
        <select value={rid} onChange={(e) => setRid(e.target.value)}>
          {(revs.data ?? [{ id: schema.latestRevisionId, revision: schema.latestRevision }]).slice().reverse().map((r: Json) => <option key={r.id} value={r.id}>{r.revision}{r.id === schema.latestRevisionId ? ` (${t("schema.latest")})` : ""}</option>)}
        </select>
      </label>
      <ErrorBox error={revs.error ?? revision.error} />
      {revision.data ? <AnnotationReview revision={revision.data} caller={caller} project={project} /> : !revision.error && <Loading />}
    </>
  );
}

export default function AnnotationsPage() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const { caller, project, error } = usePolicyContext(id);
  const schemas = useSchemas(id);
  const [sid, setSid] = useState("");
  const list: Json[] = schemas.data ?? [];
  const schema = list.find((s) => s.id === sid) ?? list[0];
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project?.name ?? t("annotations.title")}</h1>
      <ProjectNav projectId={id} />
      <ErrorBox error={schemas.error ?? error} />
      <h2 className="first">{t("annotations.title")}</h2>
      <p className="muted">{t("annotations.intro")}</p>
      {!schemas.data ? (!schemas.error && <Loading />) : !schema ? <p className="muted">{t("project.noSchemas")}</p> : (
        <div className="row" style={{ alignItems: "flex-start", flexDirection: "column" }}>
          <label>{t("annotations.schema")}<select value={schema.id} onChange={(e) => setSid(e.target.value)}>{list.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
          <div style={{ width: "100%" }}><SchemaSets key={schema.id} schema={schema} project={project} caller={caller} /></div>
        </div>
      )}
    </>
  );
}
