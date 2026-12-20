"use client";
import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useRef, useState } from "react";
import { api, ApiError, download } from "@/lib/api";
import type { Diag } from "@/lib/diagnostics";
import { latest, revocation } from "@/lib/listing";
import { displayVerdict, versionGate } from "@/lib/verdict";
import { useI18n } from "@/lib/i18n";
import {
  keys, useAction, useCapabilities, useJobDetails, useMapping, useMappingRevisions, useVerdictContext, useVersionJobs, useVersions,
} from "@/lib/queries";
import { ErrorBox, Loading, VerdictBadge } from "../../ui";
import { CodeEditor, type CodeEditorHandle } from "../../components/CodeEditor";
import { CheckResult } from "../../components/Diagnostics";
import { PlanPanel, VerifyForm } from "../../components/Obligations";
import { CompileForm, SyntheticTest } from "../../components/Adapter";
import { Refusal } from "../../components/gov/shared";

type Json = Record<string, any>;

/** Diagnostics of a check: from the response, or from a 422 problem (parse and shape errors). */
function diagnosticsOf(e: unknown): Diag[] | null {
  return e instanceof ApiError && e.errors.length > 0 ? (e.errors as Diag[]) : null;
}

function VersionCard({ v }: { v: Json }) {
  const { t } = useI18n();
  const router = useRouter();
  const caps = useCapabilities();
  const ctx = useVerdictContext();
  const jobs = useVersionJobs(v.id);
  const list: Json[] = jobs.data ?? [];
  // Listings of servers that do not report staleness are completed from the full job.
  const needDetail = list.filter((j) => j.kind === "verification" && j.verdict && !("stale" in j));
  const shown = latest(list, 3);
  const detailIds = [...new Set([...needDetail.filter((j) => shown.includes(j) || j.verdict === "verified").map((j) => j.id)])];
  const details = useJobDetails(detailIds);
  const full = new Map<string, Json>();
  detailIds.forEach((id, i) => { if (details[i]?.data) full.set(id, details[i].data); });
  const asJob = (j: Json): Json => full.get(j.id) ?? { ...j, result: j.verdict ? { verdict: j.verdict } : null };
  const pendingDetail = detailIds.some((id) => !full.has(id));
  const eligible = jobs.data && !pendingDetail ? versionGate(list.map(asJob), ctx) : null;

  const invalidate = () => [keys.versionJobs(v.id)];
  const verify = useAction((body: Json) => api("POST", `/v1/mapping-versions/${v.id}/verification-jobs`, body), invalidate);
  const compile = useAction((targets: string[]) => api("POST", `/v1/mapping-versions/${v.id}/compile`, { targets }), invalidate);
  const bundle = useAction(async () => {
    const b = await api("POST", `/v1/mapping-versions/${v.id}/bundle`);
    await download(`/v1/bundles/${b.id}/download`, `${b.id}.clbundle.zip`);
  });
  const test = useAction((body: Json) => api("POST", `/v1/mapping-versions/${v.id}/test`, body));
  const go = (j: Json) => router.push(`/jobs/${j.id}`);
  const rv = revocation(v);
  return (
    <div className="version" data-version={v.id}>
      <h3>{t("schema.revision")} {v.revision} <span className="muted">· {t("mapping.approvedBy")} {v.approvedBy}</span>
        {rv && <> <span className="badge t-COUNTEREXAMPLE">{t("mapping.revoked")}</span> <span className="muted">· {rv.by}: {rv.reason}</span></>}</h3>
      <div className="mono muted break" title={v.irDigest}>{String(v.irDigest).slice(0, 23)}…</div>
      <ErrorBox error={jobs.error ?? verify.error ?? compile.error ?? bundle.error} />
      <ul className="list">
        {shown.map((j) => (
          <li key={j.id}>
            <Link href={`/jobs/${j.id}`}>{j.kind === "compile" ? t("job.compileTitle") : t("job.title")} <span className="sr-only">{j.id}</span></Link>
            {j.kind === "verification" ? <VerdictBadge v={displayVerdict(asJob(j), ctx)} /> : <span className="badge v-neutral">{t(`jobState.${j.state}`)}</span>}
          </li>
        ))}
      </ul>
      <p className="small"><Link href={`/versions/${v.id}/graph`}>{t("graph.link")}<span className="sr-only"> {t("schema.revision")} {v.revision}</span></Link></p>
      <PlanPanel versionId={v.id} />
      {rv ? <p className="muted" role="status">{t("mapping.revokedHint")}</p> : (
        <>
          <div className="row" style={{ marginTop: 8 }}>
            <button onClick={() => verify.mutate({}, { onSuccess: go })} disabled={verify.isPending}>{t("mapping.verify")}</button>
            <button className="quiet" onClick={() => bundle.mutate(undefined)} disabled={bundle.isPending}>{t("mapping.bundle")}</button>
          </div>
          <VerifyForm caps={caps.data} busy={verify.isPending} onVerify={(body) => verify.mutate(body, { onSuccess: go })} />
          <CompileForm eligible={eligible} busy={compile.isPending} onCompile={(targets) => compile.mutate(targets, { onSuccess: go })} />
          <SyntheticTest versionId={v.id} run={(body) => test.mutateAsync(body)} />
        </>
      )}
    </div>
  );
}

export default function Mapping() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const m = useMapping(id);
  const revs = useMappingRevisions(id);
  const versions = useVersions(id);
  const [text, setText] = useState<string | null>(null);
  const [diags, setDiags] = useState<Diag[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const editor = useRef<CodeEditorHandle>(null);
  const current = text ?? revs.data?.at(-1)?.text ?? "";

  const run = async (f: () => Promise<Json>) => {
    setError(null);
    try {
      const r = await f();
      setDiags(r?.diagnostics ?? []);
      return r;
    } catch (e) {
      const d = diagnosticsOf(e);
      if (d) setDiags(d);
      setError(e);
      return null;
    }
  };
  const saveRevision = useAction((body: Json) => api("POST", `/v1/mappings/${id}/revisions`, body), () => [keys.mappingRevisions(id), keys.mapping(id)]);
  const approve = useAction((rid: string) => api("POST", `/v1/mappings/${id}/approve`, { revisionId: rid }), () => [keys.versions(id)]);
  const validate = () => run(() => api("POST", `/v1/mappings/${id}/validate`, { text: current }));
  const save = () => run(() => saveRevision.mutateAsync({ text: current }));

  if (!m.data) return <><ErrorBox error={m.error} />{!m.error && <Loading />}</>;
  const vs: Json[] = versions.data ?? [];
  return (
    <>
      <p><Link href={`/projects/${m.data.projectId}`}>{t("common.back")}</Link></p>
      <h1>{m.data.name}</h1>
      <p><Link href={`/mappings/${id}/contract`}>{t("policy.editContract")}</Link></p>
      <ErrorBox error={error ?? revs.error ?? versions.error} />
      <Refusal error={approve.error}><p><Link href={`/mappings/${id}/contract`}>{t("approvals.openContract")}</Link></p></Refusal>
      <div className="split">
        <section aria-labelledby="editor-h">
          <h2 id="editor-h" className="first">{t("mapping.text")}</h2>
          <p className="muted small" id="editor-help">{t("mapping.editorHelp")}</p>
          <CodeEditor ref={editor} value={current} onChange={(s) => { setText(s); setDiags(null); }} label={t("mapping.text")} describedBy="editor-help" diagnostics={diags ?? []} minHeight={420} />
          <div className="row" style={{ marginTop: 10 }}>
            <button className="quiet" onClick={validate}>{t("mapping.check")}</button>
            <button onClick={save} disabled={saveRevision.isPending}>{t("mapping.saveRevision")}</button>
          </div>
          {diags && <CheckResult diagnostics={diags} onJump={(l, c) => editor.current?.focusAt(l, c)} />}
        </section>
        <section aria-labelledby="versions-h">
          <h2 id="versions-h" className="first">{t("mapping.versions")}</h2>
          {vs.length === 0 && <p className="muted">{t("mapping.noVersions")}</p>}
          {vs.slice().reverse().map((v) => <VersionCard key={v.id} v={v} />)}
          <h2>{t("mapping.revisions")}</h2>
          <ul className="list">
            {(revs.data ?? []).slice().reverse().map((r: Json) => {
              const errs = (r.diagnostics ?? []).filter((d: Diag) => (d.severity ?? "error") === "error").length;
              const notes = (r.diagnostics ?? []).length - errs;
              return (
                <li key={r.id}>
                  <button className="link" onClick={() => { setText(r.text); setDiags(r.diagnostics ?? []); }}>{t("mapping.loadRevision", { n: r.revision })}</button>
                  {notes > 0 && <span className="badge t-UNKNOWN">{t("mapping.notesCount", { n: notes })}</span>}
                  {r.ok ? <button onClick={() => approve.mutate(r.id)} disabled={approve.isPending}>{t("mapping.approve")} <span className="sr-only">{t("schema.revision")} {r.revision}</span></button>
                    : <span className="t-COUNTEREXAMPLE badge">{t("mapping.errorCount", { n: errs })}</span>}
                </li>
              );
            })}
          </ul>
        </section>
      </div>
    </>
  );
}
