"use client";
// Compile & adapter output (spec §3 "safe preview/checksum, run synthetic test"). Previews
// show source text in <pre> through React (escaped, never evaluated or inserted as HTML).
// The synthetic test runs fixtures typed here against the interpreter and the WASM build:
// an empirical test, not a proof (spec §9 "synthetic fixtures/profile only").
import Link from "next/link";
import { useState } from "react";
import { fetchBytes } from "@/lib/api";
import { checkFixtures, decodePreview, gatingJob, MAX_TEST_SAMPLES, PREVIEW_CAP, previewable, TARGETS, testView } from "@/lib/compile";
import { parse, stringify } from "@/lib/json";
import { useI18n } from "@/lib/i18n";
import { download } from "@/lib/api";
import { CopyButton, ErrorBox } from "../ui";

type Json = Record<string, any>;

function Preview({ jobId, index, a }: { jobId: string; index: number; a: Json }) {
  const { t } = useI18n();
  const [state, setState] = useState<{ text: string; truncated: boolean } | "binary" | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [open, setOpen] = useState(false);
  const toggle = async () => {
    if (open) { setOpen(false); return; }
    setOpen(true);
    if (state) return;
    try {
      const bytes = await fetchBytes(`/v1/compilation-jobs/${jobId}/artifacts/${index}`);
      setState(decodePreview(bytes) ?? "binary");
    } catch (e) { setError(e); }
  };
  const id = `preview-${index}`;
  return (
    <>
      <button type="button" className="quiet small" aria-expanded={open} aria-controls={id} onClick={toggle}>{open ? t("adapter.hidePreview") : t("adapter.preview")}<span className="sr-only"> {a.path}</span></button>
      {open && (
        <div id={id} className="preview">
          <ErrorBox error={error} />
          {state === "binary" ? <p className="muted">{t("adapter.binary")}</p> : state ? (
            <>
              <p className="muted small">{t("adapter.previewNote")}{state.truncated ? ` ${t("adapter.truncated", { n: PREVIEW_CAP })}` : ""}</p>
              <pre className="witness" tabIndex={0} aria-label={t("adapter.previewOf", { path: a.path })}>{state.text}</pre>
            </>
          ) : !error ? <p className="muted">{t("common.loading")}</p> : null}
        </div>
      )}
    </>
  );
}

/** Artifacts of a compile job with full digests, previews and the differential self-test. */
export function Artifacts({ job }: { job: Json }) {
  const { t } = useI18n();
  const [error, setError] = useState<unknown>(null);
  const res = job.result ?? {};
  const artifacts: Json[] = res.artifacts ?? [];
  const gate = gatingJob(job);
  return (
    <section aria-labelledby="artifacts">
      <h2 id="artifacts">{t("job.artifacts")}</h2>
      <ErrorBox error={error} />
      <table className="kv">
        <tbody>
          <tr><th scope="row">{t("adapter.gatedBy")}</th><td>{gate ? <Link href={`/jobs/${gate}`}>{gate}</Link> : <span className="scope-inline">{t("adapter.unverified")}</span>}</td></tr>
          {res.differential && <tr><th scope="row">{t("adapter.differential")}</th><td>{t("adapter.differentialValue", { cases: res.differential.cases, backend: res.differential.backend })}</td></tr>}
          {res.irDigest && <tr><th scope="row">{t("adapter.irDigest")}</th><td className="mono break">{res.irDigest}</td></tr>}
          {res.runtimeDigest && <tr><th scope="row">{t("adapter.runtimeDigest")}</th><td className="mono break">{res.runtimeDigest}</td></tr>}
        </tbody>
      </table>
      <table>
        <thead><tr><th scope="col">{t("adapter.path")}</th><th scope="col">{t("adapter.target")}</th><th scope="col">{t("adapter.sha256")}</th><th scope="col">{t("adapter.bytes")}</th><th scope="col">{t("adapter.actions")}</th></tr></thead>
        <tbody>
          {artifacts.map((a, i) => (
            <tr key={a.path}>
              <td><code>{a.path}</code></td>
              <td>{a.target}</td>
              <td className="mono break">{a.sha256} <CopyButton text={String(a.sha256)} label={t("adapter.copyDigest", { path: a.path })} /></td>
              <td className="mono">{a.size}</td>
              <td>
                <div className="row-tight">
                  {previewable(a) && <Preview jobId={job.id} index={i} a={a} />}
                  <button type="button" className="quiet small" onClick={() => download(`/v1/compilation-jobs/${job.id}/artifacts/${i}`, String(a.path).split("/").pop() ?? "artifact").catch(setError)}>
                    {t("job.download")}<span className="sr-only"> {a.path}</span>
                  </button>
                </div>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

/** Choose compile targets; warns when no current verified result gates this version. */
export function CompileForm({ eligible, onCompile, busy }: { eligible: boolean | null; onCompile: (targets: string[]) => void; busy?: boolean }) {
  const { t } = useI18n();
  const [targets, setTargets] = useState<string[]>([...TARGETS]);
  return (
    <form className="panel" onSubmit={(e) => { e.preventDefault(); onCompile(targets); }}>
      <fieldset>
        <legend>{t("adapter.targets")}</legend>
        {TARGETS.map((x) => (
          <label key={x} className="check">
            <input type="checkbox" checked={targets.includes(x)} onChange={(e) => setTargets(e.target.checked ? [...targets, x] : targets.filter((y) => y !== x))} /> {t(`target.${x}`)}
          </label>
        ))}
      </fieldset>
      {eligible === false && <p className="scope" role="note">{t("mapping.compileBlocked")}</p>}
      <button type="submit" className="quiet" disabled={busy || targets.length === 0}>{t("mapping.compile")}</button>
    </form>
  );
}

const EXAMPLE = '[\n  {"name": "example", "input": {}}\n]';

/** Run synthetic fixtures against the interpreter and the WASM build (POST /test). */
export function SyntheticTest({ versionId, run }: { versionId: string; run: (body: { fixtures: Json[]; samples: number }) => Promise<Json> }) {
  const { t } = useI18n();
  const [text, setText] = useState(EXAMPLE);
  const [samples, setSamples] = useState("300");
  const [result, setResult] = useState<Json | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [invalid, setInvalid] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const n = Number(samples);
  const samplesOk = Number.isInteger(n) && n >= 0 && n <= MAX_TEST_SAMPLES;
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null); setInvalid(null); setResult(null);
    let v: unknown;
    try { v = parse(text); } catch (err) { setInvalid(t("test.badJson", { message: (err as Error).message })); return; }
    const c = checkFixtures(v);
    if (!c.ok) { setInvalid(t(c.key, c.vars)); return; }
    if (!samplesOk) return;
    setBusy(true);
    try { setResult(await run({ fixtures: c.fixtures, samples: n })); } catch (err) { setError(err); } finally { setBusy(false); }
  };
  const view = result ? testView(result) : null;
  const fid = `fixtures-${versionId}`;
  return (
    <details className="panel">
      <summary>{t("test.title")}</summary>
      <form onSubmit={submit} className="grid-form" noValidate>
        <p className="scope" role="note">{t("test.syntheticOnly")}</p>
        <label htmlFor={fid}>{t("test.fixtures")}</label>
        <textarea id={fid} value={text} onChange={(e) => setText(e.target.value)} spellCheck={false} style={{ minHeight: 120 }} aria-invalid={!!invalid} aria-describedby={invalid ? `${fid}-err` : `${fid}-help`} />
        <span className="muted small" id={`${fid}-help`}>{t("test.fixturesHelp")}</span>
        {invalid && <span className="field-error" id={`${fid}-err`} role="alert">{invalid}</span>}
        <label>
          {t("test.samples")} <span className="muted">({t("verify.max", { max: String(MAX_TEST_SAMPLES) })})</span>
          <input type="number" min={0} max={MAX_TEST_SAMPLES} value={samples} onChange={(e) => setSamples(e.target.value)} aria-invalid={!samplesOk} />
        </label>
        <div><button type="submit" disabled={busy || !samplesOk}>{t("test.run")}</button></div>
      </form>
      <ErrorBox error={error} />
      {view && (
        <div className={view.ok ? "panel-empirical" : "error"} role="status" data-testid="test-report">
          <strong>{t("test.empirical")}</strong>
          <ul>
            <li>{t("test.fixturesResult", { passed: view.passed, failed: view.failed.length })}</li>
            {view.failed.map((f, i) => <li key={i}><code>{f}</code></li>)}
            <li>{t("test.differentialResult", { cases: view.cases, mismatches: view.mismatches.length, backend: view.backend })}</li>
            {view.mismatches.map((m, i) => <li key={`m${i}`}><code>{stringify(m)}</code></li>)}
          </ul>
        </div>
      )}
    </details>
  );
}
