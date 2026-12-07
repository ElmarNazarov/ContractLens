"use client";
import { useParams } from "next/navigation";
import { useEffect, useState } from "react";
import { api, download, token } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { ErrorBox, Status } from "../../ui";

const TERMINAL = ["succeeded", "failed", "cancelled"];

export default function Job() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const [job, setJob] = useState<any>(null);
  const [live, setLive] = useState<Record<string, string>>({});
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    let stop = false;
    let es: EventSource | null = null;
    const poll = async () => {
      while (!stop) {
        try {
          const j = await api("GET", `/v1/verification-jobs/${id}`);
          setJob(j);
          if (TERMINAL.includes(j.state)) return;
        } catch (e) { setError(e); return; }
        await new Promise((r) => setTimeout(r, 800));
      }
    };
    poll();
    // Live per-obligation progress; EventSource cannot send headers, so team tokens use polling only.
    if (!token()) {
      es = new EventSource(`/api/v1/verification-jobs/${id}/events`);
      es.addEventListener("obligation", (ev) => {
        const d = JSON.parse((ev as MessageEvent).data);
        setLive((l) => ({ ...l, [d.obligation]: d.status }));
      });
      es.addEventListener("end", () => es?.close());
      es.onerror = () => es?.close();
    }
    return () => { stop = true; es?.close(); };
  }, [id]);

  if (!job) return <><ErrorBox error={error} /><p className="muted">{t("common.loading")}</p></>;
  const report = job.result?.report;
  const results: any[] = report?.results ?? [];
  const verdict = job.result?.verdict;
  // Proofs that rely on a narrowing of the legal domain by the proof profile (docs/proof-scope.md).
  const narrowed: string[] = report?.narrowedScope ?? [];
  const liveIds = Object.keys(live);
  const strip = results.length ? results.map((r) => ({ id: r.id, s: r.status })) : liveIds.map((k) => ({ id: k, s: live[k] }));
  const artifacts: any[] = job.result?.artifacts ?? [];
  return (
    <>
      <h1>{job.kind === "compile" ? t("job.compileTitle") : t("job.title")} <span className="mono muted" style={{ fontSize: 14 }}>{job.id}</span></h1>
      <ErrorBox error={error} />
      {job.kind === "verification" && (
        <section aria-label={t("job.verdict")}>
          <p className={`verdict v-${verdict ?? ""}`}>{verdict ? t(`verdict.${verdict}`) : job.state === "queued" ? t("job.waiting") : job.state}</p>
          {narrowed.length > 0 && (
            <div className="scope" role="note">
              <strong>{t("job.narrowedScope")}</strong>
              <ul>{narrowed.map((n, i) => <li key={i}><code>{n}</code></li>)}</ul>
              <span className="muted">{t("job.narrowedScopeHelp")}</span>
            </div>
          )}
          <div className="strip" role="img" aria-label={strip.map((x) => `${x.id}: ${t(`status.${x.s}`)}`).join(", ")}>
            {strip.map((x) => <a key={x.id} href={`#ob-${x.id}`} className={`s-${x.s}`} title={`${x.id}: ${t(`status.${x.s}`)}`} />)}
            {strip.length === 0 && <span className="s-pending" style={{ flex: 1 }} />}
          </div>
          <p className="muted" style={{ fontSize: 13 }}>{t("status.help")}</p>
        </section>
      )}
      {!TERMINAL.includes(job.state) && (
        <button className="quiet" onClick={() => api("POST", `/v1/verification-jobs/${id}/cancel`).then(setJob, setError)}>{t("job.cancel")}</button>
      )}
      {job.error && <div className="error" role="alert">{job.error.code}: {job.error.message}</div>}
      {results.length > 0 && (
        <>
          <h2>{t("job.obligations")}</h2>
          <table>
            <thead><tr><th scope="col">ID</th><th scope="col">{t("job.state")}</th><th scope="col">{t("job.empirical")}</th><th scope="col">ms</th></tr></thead>
            <tbody>
              {results.map((r) => (
                <tr key={r.id} id={`ob-${r.id}`}>
                  <td><code>{r.id}</code>{r.reason && <div className="muted" style={{ fontSize: 13 }}>{r.reason}</div>}
                    {r.witness?.validated && (
                      <details open={r.status === "COUNTEREXAMPLE"}><summary>{r.status === "COUNTEREXAMPLE" ? `${t("job.witness")}: ${r.witness.explanation}` : t("job.example")}</summary>
                        <pre className="witness">{JSON.stringify(r.witness.inputs, null, 2)}</pre></details>
                    )}
                  </td>
                  <td><Status s={r.status} /></td>
                  <td>{r.empirical ? `${r.empirical.status} (${r.empirical.samples})` : "—"}</td>
                  <td className="mono">{r.elapsedMs}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {report.assumptions?.length > 0 && (<><h3>{t("job.assumptions")}</h3><ul>{report.assumptions.map((a: string, i: number) => <li key={i}>{a}</li>)}</ul></>)}
          <p className="muted">{t("job.solver")}: {report.solver ? `${report.solver.name} ${report.solver.version} (${report.solver.mode})` : "—"}</p>
        </>
      )}
      {artifacts.length > 0 && (
        <>
          <h2>{t("job.artifacts")}</h2>
          <table>
            <thead><tr><th scope="col">Path</th><th scope="col">sha256</th><th scope="col">bytes</th><th /></tr></thead>
            <tbody>{artifacts.map((a, i) => (
              <tr key={a.path}><td><code>{a.path}</code></td><td className="mono" title={a.sha256}>{a.sha256.slice(7, 19)}…</td><td className="mono">{a.size}</td>
                <td><button className="quiet" onClick={() => download(`/v1/compilation-jobs/${id}/artifacts/${i}`, a.path.split("/").pop()).catch(setError)}>{t("job.download")}</button></td></tr>
            ))}</tbody>
          </table>
        </>
      )}
    </>
  );
}
