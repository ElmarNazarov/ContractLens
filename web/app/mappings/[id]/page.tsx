"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useEffect, useState } from "react";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { ErrorBox } from "../../ui";

export default function Mapping() {
  const { id } = useParams<{ id: string }>();
  const router = useRouter();
  const { t } = useI18n();
  const [m, setM] = useState<any>(null);
  const [revs, setRevs] = useState<any[]>([]);
  const [versions, setVersions] = useState<any[]>([]);
  const [jobs, setJobs] = useState<Record<string, any[]>>({});
  const [text, setText] = useState("");
  const [check, setCheck] = useState<any>(null);
  const [error, setError] = useState<unknown>(null);

  const load = async () => {
    try {
      const mm = await api("GET", `/v1/mappings/${id}`);
      setM(mm);
      const r = (await api("GET", `/v1/mappings/${id}/revisions?limit=200`)).items;
      setRevs(r);
      setText((cur) => cur || (r.at(-1)?.text ?? ""));
      const v = (await api("GET", `/v1/mappings/${id}/versions?limit=200`)).items;
      setVersions(v);
      const j: Record<string, any[]> = {};
      for (const x of v) j[x.id] = (await api("GET", `/v1/mapping-versions/${x.id}/jobs?limit=50`)).items;
      setJobs(j);
    } catch (e) { setError(e); }
  };
  useEffect(() => { load(); }, [id]);

  const act = async (f: () => Promise<any>) => { setError(null); try { return await f(); } catch (e) { setError(e); } };
  const validate = () => act(async () => setCheck(await api("POST", `/v1/mappings/${id}/validate`, { text })));
  const saveRevision = () => act(async () => { await api("POST", `/v1/mappings/${id}/revisions`, { text }); setCheck(null); load(); });
  const approve = (rid: string) => act(async () => { await api("POST", `/v1/mappings/${id}/approve`, { revisionId: rid }); load(); });
  const verify = (vid: string) => act(async () => { const j = await api("POST", `/v1/mapping-versions/${vid}/verification-jobs`, {}); router.push(`/jobs/${j.id}`); });
  const compile = (vid: string) => act(async () => { const j = await api("POST", `/v1/mapping-versions/${vid}/compile`, {}); router.push(`/jobs/${j.id}`); });
  const bundle = (vid: string) => act(async () => { const b = await api("POST", `/v1/mapping-versions/${vid}/bundle`); window.location.href = `/api/v1/bundles/${b.id}/download`; });

  if (!m) return <><ErrorBox error={error} /><p className="muted">{t("common.loading")}</p></>;
  const errors = (check?.diagnostics ?? []).filter((d: any) => d.severity === "error");
  return (
    <>
      <p><Link href={`/projects/${m.projectId}`}>{t("common.back")}</Link></p>
      <h1>{m.name}</h1>
      <ErrorBox error={error} />
      <div className="split">
        <section>
          <label>{t("mapping.text")}<textarea value={text} onChange={(e) => { setText(e.target.value); setCheck(null); }} spellCheck={false} style={{ minHeight: 420 }} /></label>
          <div className="row" style={{ marginTop: 10 }}>
            <button className="quiet" onClick={validate}>{t("mapping.check")}</button>
            <button onClick={saveRevision}>{t("mapping.saveRevision")}</button>
          </div>
          {check && (errors.length === 0 ? <p className="ok" role="status">{t("mapping.checkOk")}</p> : (
            <div className="error" role="alert"><strong>{t("mapping.typeErrors")}</strong>
              <ul>{errors.map((d: any, i: number) => <li key={i}><code>{d.path}</code>: {d.message}</li>)}</ul></div>
          ))}
        </section>
        <section>
          <h2 style={{ marginTop: 0 }}>{t("mapping.versions")}</h2>
          {versions.length === 0 && <p className="muted">—</p>}
          {versions.slice().reverse().map((v) => (
            <div key={v.id} style={{ borderBottom: "1px solid var(--rule)", padding: "10px 0" }}>
              <div><strong>{t("schema.revision")} {v.revision}</strong> <span className="muted">· {t("mapping.approvedBy")} {v.approvedBy}</span></div>
              <div className="mono muted" title={v.irDigest}>{String(v.irDigest).slice(0, 23)}…</div>
              <ul className="list">
                {(jobs[v.id] ?? []).slice(-3).reverse().map((j) => (
                  <li key={j.id}><Link href={`/jobs/${j.id}`}>{j.kind === "compile" ? t("job.compileTitle") : t("job.title")}</Link>
                    <span className={`badge v-${j.verdict ?? ""}`}>{j.verdict ? t(`verdict.${j.verdict}`) : j.state}</span></li>
                ))}
              </ul>
              <div className="row" style={{ marginTop: 8 }}>
                <button onClick={() => verify(v.id)}>{t("mapping.verify")}</button>
                <button className="quiet" onClick={() => compile(v.id)}>{t("mapping.compile")}</button>
                <button className="quiet" onClick={() => bundle(v.id)}>{t("mapping.bundle")}</button>
              </div>
            </div>
          ))}
          <h2>{t("mapping.revisions")}</h2>
          <ul className="list">
            {revs.slice().reverse().map((r) => (
              <li key={r.id}>
                <button className="quiet" style={{ border: 0, padding: 0 }} onClick={() => setText(r.text)}>{t("schema.revision")} {r.revision}</button>
                {r.ok ? <button onClick={() => approve(r.id)}>{t("mapping.approve")}</button> : <span className="t-COUNTEREXAMPLE badge">{r.diagnostics.filter((d: any) => d.severity === "error").length} ✕</span>}
              </li>
            ))}
          </ul>
        </section>
      </div>
    </>
  );
}
