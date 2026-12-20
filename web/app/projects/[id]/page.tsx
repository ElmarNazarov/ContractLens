"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useRef, useState } from "react";
import { api, ApiError } from "@/lib/api";
import type { Diag } from "@/lib/diagnostics";
import { useI18n } from "@/lib/i18n";
import { keys, useAction, useMappings, useProject, useSchemaRevision, useSchemaRevisions, useSchemas } from "@/lib/queries";
import { ErrorBox, Loading, Where } from "../../ui";
import { SchemaViewer } from "../../components/SchemaViewer";
import { CodeEditor, type CodeEditorHandle } from "../../components/CodeEditor";
import { CheckResult } from "../../components/Diagnostics";
import { ProjectNav } from "../../components/gov/shared";

type Json = Record<string, any>;

const FORMATS = ["jsonschema", "openapi", "graphql", "sqlddl", "odata", "csv"];
const STARTER = `apiVersion: contractlens.io/v1
name: my-mapping
source: source_schema#Entity
target: target_schema#Entity
mode: preserve_selected
preserve: []
mapping: {}
`;

/** One schema: revision selector and the format viewer of the selected revision. */
function SchemaCard({ s }: { s: Json }) {
  const { t } = useI18n();
  const revs = useSchemaRevisions(s.id);
  const [rid, setRid] = useState<string | null>(null);
  const selected = rid ?? s.latestRevisionId;
  const r = useSchemaRevision(selected);
  const sel = `rev-${s.id}`;
  return (
    <section className="schema" aria-labelledby={`h-${s.id}`}>
      <h3 id={`h-${s.id}`}>{s.name} <span className="muted">· {r.data?.format}</span></h3>
      <div className="row">
        <label htmlFor={sel}>{t("schema.revisionSelect")}</label>
        <select id={sel} value={selected ?? ""} onChange={(e) => setRid(e.target.value)}>
          {(revs.data ?? [{ id: s.latestRevisionId, revision: s.latestRevision }]).slice().reverse().map((x: Json) => (
            <option key={x.id} value={x.id}>{t("schema.revision")} {x.revision}{x.id === s.latestRevisionId ? ` (${t("schema.latest")})` : ""}</option>
          ))}
        </select>
      </div>
      <ErrorBox error={r.error ?? revs.error} />
      {r.data && (
        <>
          <p className="muted small">{t("schema.entities")}: {Object.keys(r.data.ir?.entities ?? {}).map((e) => <code key={e} className="op">{s.name}#{e}</code>)}</p>
          <SchemaViewer ir={r.data.ir} diagnostics={r.data.diagnostics ?? []} label={t("schema.treeLabel", { name: s.name })} />
        </>
      )}
    </section>
  );
}

function ValidateResult({ v }: { v: Json }) {
  const { t } = useI18n();
  return (
    <div className={v.valid ? "panel" : "error"} role="status">
      <strong>{v.valid ? t("schema.previewValid") : t("schema.previewInvalid")}</strong> {v.message && <span>{v.message}</span>}
      {v.entities && <p className="small">{t("schema.entities")}: {v.entities.map((e: string) => <code key={e} className="op">{e}</code>)}</p>}
      {(v.unsupported ?? []).length > 0 && <ul>{v.unsupported.map((u: Json, i: number) => <li key={i} className="unsupported"><code>{u.path || "/"}</code> {t("schema.unsupportedAt", { keyword: u.keyword, reason: u.reason })}</li>)}</ul>}
      {(v.diagnostics ?? []).length > 0 && <ul>{v.diagnostics.map((d: Json, i: number) => <li key={i}><code>{d.path || "/"}</code> <Where span={d.span} /> {d.message} <code className="muted">{d.code}</code></li>)}</ul>}
    </div>
  );
}

export default function Project() {
  const { id } = useParams<{ id: string }>();
  const router = useRouter();
  const { t } = useI18n();
  const project = useProject(id);
  const schemas = useSchemas(id);
  const mappings = useMappings(id);
  const [sName, setSName] = useState("");
  const [sFormat, setSFormat] = useState("");
  const [sText, setSText] = useState("");
  const [fileName, setFileName] = useState<string | null>(null);
  const [preview, setPreview] = useState<Json | null>(null);
  const [mText, setMText] = useState(STARTER);
  const [mDiags, setMDiags] = useState<Diag[] | null>(null);
  const editor = useRef<CodeEditorHandle>(null);

  const existing = (schemas.data ?? []).find((s: Json) => s.name === sName);
  const body = () => ({ text: sText, format: sFormat || null, ...(fileName ? { fileName } : {}) });
  const importSchema = useAction(
    () => existing ? api("POST", `/v1/schemas/${existing.id}/revisions`, body()) : api("POST", `/v1/projects/${id}/schemas`, { name: sName, ...body() }),
    () => [keys.schemas(id), ...(existing ? [keys.schemaRevisions(existing.id)] : [])],
  );
  const validate = useAction(() => api("POST", `/v1/schemas/${existing!.id}/validate`, body()));
  const createMapping = useAction((text: string) => api("POST", `/v1/projects/${id}/mappings`, { text }), () => [keys.mappings(id)]);

  const submitSchema = (e: React.FormEvent) => {
    e.preventDefault();
    importSchema.mutate(undefined, { onSuccess: () => { setSText(""); setFileName(null); setPreview(null); } });
  };
  const saveMapping = (e: React.FormEvent) => {
    e.preventDefault();
    setMDiags(null);
    createMapping.mutate(mText, {
      onSuccess: (r: Json) => router.push(`/mappings/${r.mapping.id}`),
      onError: (err) => { if (err instanceof ApiError && err.errors.length) setMDiags(err.errors as Diag[]); },
    });
  };
  const readFile = async (f: File | undefined) => {
    if (!f) return;
    setSText(await f.text());
    setFileName(f.name);
    if (!sName) setSName(f.name.replace(/\.[^.]+$/, "").replace(/[^A-Za-z0-9_-]/g, "_").slice(0, 64));
  };

  if (!project.data) return <><ErrorBox error={project.error} />{!project.error && <Loading />}</>;
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project.data.name}</h1>
      <ProjectNav projectId={id} />
      <ErrorBox error={schemas.error ?? mappings.error} />
      <div className="split">
        <section aria-labelledby="schemas">
          <h2 id="schemas" className="first">{t("project.schemas")}</h2>
          {schemas.data?.length === 0 && <p className="muted">{t("project.noSchemas")}</p>}
          {(schemas.data ?? []).map((s: Json) => <SchemaCard key={s.id} s={s} />)}
          <h3>{t("schema.importTitle")}</h3>
          <form onSubmit={submitSchema} className="grid-form">
            <div className="row">
              <label>{t("schema.name")}<input value={sName} onChange={(e) => { setSName(e.target.value); setPreview(null); }} required pattern="[A-Za-z0-9_\-]{1,64}" /></label>
              <label>{t("schema.format")}
                <select value={sFormat} onChange={(e) => setSFormat(e.target.value)}>
                  <option value="">{t("schema.auto")}</option>
                  {FORMATS.map((f) => <option key={f} value={f}>{f}</option>)}
                </select>
              </label>
              <label>{t("schema.file")}<input type="file" onChange={(e) => readFile(e.target.files?.[0])} /></label>
            </div>
            <label>{t("schema.text")}<textarea value={sText} onChange={(e) => { setSText(e.target.value); setFileName(null); setPreview(null); }} required style={{ minHeight: 140 }} spellCheck={false} /></label>
            <p className="muted small">{existing ? t("schema.newRevisionOf", { name: existing.name }) : t("schema.newSchema")}</p>
            <div className="row">
              <button type="submit" disabled={importSchema.isPending}>{t("schema.import")}</button>
              {existing && <button type="button" className="quiet" disabled={!sText || validate.isPending} onClick={() => validate.mutate(undefined, { onSuccess: setPreview })}>{t("schema.validate")}</button>}
            </div>
            <ErrorBox error={importSchema.error ?? validate.error} />
            {preview && <ValidateResult v={preview} />}
          </form>
        </section>
        <section aria-labelledby="mappings">
          <h2 id="mappings" className="first">{t("project.mappings")}</h2>
          {mappings.data?.length === 0 ? <p className="muted">{t("project.noMappings")}</p> : (
            <ul className="list">{(mappings.data ?? []).map((m: Json) => <li key={m.id}><Link href={`/mappings/${m.id}`}>{m.name}</Link><span className="muted">{t("schema.revision")} {m.latestRevision}</span></li>)}</ul>
          )}
          <h3>{t("mapping.newTitle")}</h3>
          <form onSubmit={saveMapping} className="grid-form">
            <p className="muted small" id="new-mapping-help">{t("mapping.editorHelp")}</p>
            <CodeEditor ref={editor} value={mText} onChange={(s) => { setMText(s); setMDiags(null); }} label={t("mapping.text")} describedBy="new-mapping-help" diagnostics={mDiags ?? []} />
            <ErrorBox error={createMapping.error} />
            {mDiags && <CheckResult diagnostics={mDiags} onJump={(l, c) => editor.current?.focusAt(l, c)} />}
            <div><button type="submit" disabled={createMapping.isPending}>{t("mapping.save")}</button></div>
          </form>
        </section>
      </div>
    </>
  );
}
