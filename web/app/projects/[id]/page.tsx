"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useEffect, useState } from "react";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { ErrorBox } from "../../ui";

const FORMATS = ["jsonschema", "openapi", "graphql", "sqlddl", "odata", "csv"];
const STARTER = `apiVersion: contractlens.io/v1
name: my-mapping
source: source_schema#Entity
target: target_schema#Entity
mode: preserve_selected
preserve: []
mapping: {}
`;

export default function Project() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const [project, setProject] = useState<any>(null);
  const [schemas, setSchemas] = useState<any[]>([]);
  const [mappings, setMappings] = useState<any[]>([]);
  const [revs, setRevs] = useState<Record<string, any>>({});
  const [error, setError] = useState<unknown>(null);
  const [sName, setSName] = useState("");
  const [sFormat, setSFormat] = useState("");
  const [sText, setSText] = useState("");
  const [mText, setMText] = useState(STARTER);

  const load = async () => {
    try {
      setProject(await api("GET", `/v1/projects/${id}`));
      const s = (await api("GET", `/v1/projects/${id}/schemas?limit=200`)).items;
      setSchemas(s);
      setMappings((await api("GET", `/v1/projects/${id}/mappings?limit=200`)).items);
      const r: Record<string, any> = {};
      for (const x of s) if (x.latestRevisionId) r[x.id] = await api("GET", `/v1/schema-revisions/${x.latestRevisionId}`);
      setRevs(r);
    } catch (e) { setError(e); }
  };
  useEffect(() => { load(); }, [id]);

  const importSchema = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    try {
      const existing = schemas.find((s) => s.name === sName);
      if (existing) await api("POST", `/v1/schemas/${existing.id}/revisions`, { text: sText, format: sFormat || null });
      else await api("POST", `/v1/projects/${id}/schemas`, { name: sName, text: sText, format: sFormat || null });
      setSText("");
      load();
    } catch (err) { setError(err); }
  };
  const saveMapping = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    try {
      const r = await api("POST", `/v1/projects/${id}/mappings`, { text: mText });
      window.location.href = `/mappings/${r.mapping.id}`;
    } catch (err) { setError(err); }
  };
  const readFile = async (f: File | undefined) => {
    if (!f) return;
    setSText(await f.text());
    if (!sName) setSName(f.name.replace(/\.[^.]+$/, "").replace(/[^A-Za-z0-9_-]/g, "_").slice(0, 64));
  };

  if (!project) return <><ErrorBox error={error} /><p className="muted">{t("common.loading")}</p></>;
  return (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project.name}</h1>
      <ErrorBox error={error} />
      <div className="split">
        <section aria-labelledby="schemas">
          <h2 id="schemas">{t("project.schemas")}</h2>
          {schemas.length === 0 && <p className="muted">{t("project.noSchemas")}</p>}
          {schemas.map((s) => {
            const r = revs[s.id];
            return (
              <div key={s.id} style={{ marginBottom: 18 }}>
                <h3>{s.name} <span className="muted">· {t("schema.revision")} {s.latestRevision} · {r?.format}</span></h3>
                {r && <p className="muted" style={{ margin: 0 }}>{t("schema.entities")}: {Object.keys(r.ir.entities).map((e) => <code key={e} style={{ marginRight: 8 }}>{s.name}#{e}</code>)}</p>}
                {r && (r.diagnostics.length > 0 || r.unsupported.length > 0) && (
                  <details><summary>{t("schema.warnings")} ({r.diagnostics.length + r.unsupported.length})</summary>
                    <ul>{r.diagnostics.map((d: any, i: number) => <li key={i}><code>{d.path}</code> {d.message}</li>)}
                      {r.unsupported.map((d: any, i: number) => <li key={`u${i}`}><code>{d.path}</code> {d.keyword}: {d.reason}</li>)}</ul>
                  </details>
                )}
              </div>
            );
          })}
          <form onSubmit={importSchema} style={{ display: "grid", gap: 10 }}>
            <div className="row">
              <label>{t("schema.name")}<input value={sName} onChange={(e) => setSName(e.target.value)} required pattern="[A-Za-z0-9_\-]{1,64}" /></label>
              <label>{t("schema.format")}
                <select value={sFormat} onChange={(e) => setSFormat(e.target.value)}>
                  <option value="">{t("schema.auto")}</option>
                  {FORMATS.map((f) => <option key={f} value={f}>{f}</option>)}
                </select>
              </label>
              <input type="file" aria-label={t("schema.text")} onChange={(e) => readFile(e.target.files?.[0])} />
            </div>
            <label>{t("schema.text")}<textarea value={sText} onChange={(e) => setSText(e.target.value)} required style={{ minHeight: 140 }} /></label>
            <div><button type="submit">{t("schema.import")}</button></div>
          </form>
        </section>
        <section aria-labelledby="mappings">
          <h2 id="mappings">{t("project.mappings")}</h2>
          {mappings.length === 0 ? <p className="muted">{t("project.noMappings")}</p> : (
            <ul className="list">{mappings.map((m) => <li key={m.id}><Link href={`/mappings/${m.id}`}>{m.name}</Link><span className="muted">{t("schema.revision")} {m.latestRevision}</span></li>)}</ul>
          )}
          <form onSubmit={saveMapping} style={{ display: "grid", gap: 10, marginTop: 16 }}>
            <label>{t("mapping.text")}<textarea value={mText} onChange={(e) => setMText(e.target.value)} spellCheck={false} /></label>
            <div><button type="submit">{t("mapping.save")}</button></div>
          </form>
        </section>
      </div>
    </>
  );
}
