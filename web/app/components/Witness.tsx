"use client";
// Counterexample Lab (spec §3 "minimal structured witness, source→target→back and exact
// loss"; §8.3 "two original inputs for collision, expected vs roundtrip, actual values,
// path/field spans, proof scope"). Only witnesses the reference interpreter replayed are
// shown. Repair suggestions are read-only: copy a patch, never apply it.
import Link from "next/link";
import { hasKey, useI18n } from "@/lib/i18n";
import { rowView } from "@/lib/obligations";
import { roles, runtimeError, shownWitnesses, witnessRows, type ShownWitness } from "@/lib/witness";
import { CopyButton, Status, ValueCell } from "../ui";
import { ProfilePanel } from "./Profile";

type Json = Record<string, any>;

/** Inputs side by side, one row per field path; rows where they differ are marked. */
export function WitnessTable({ inputs, headers, caption }: { inputs: unknown[]; headers: string[]; caption?: string }) {
  const { t } = useI18n();
  const rows = witnessRows(inputs);
  const many = inputs.length > 1;
  return (
    <table className="witness-table">
      {caption && <caption>{caption}</caption>}
      <thead>
        <tr>
          <th scope="col">{t("lab.path")}</th>
          {headers.map((h, i) => <th scope="col" key={i}>{h}</th>)}
          {many && <th scope="col">{t("lab.compare")}</th>}
        </tr>
      </thead>
      <tbody>
        {rows.map((r) => (
          <tr key={r.path} className={r.differs ? "differs" : undefined}>
            <th scope="row"><code>{r.path || t("lab.wholeValue")}</code></th>
            {r.cells.map((c, i) => <td key={i}><ValueCell c={c} /></td>)}
            {many && <td>{r.differs ? <strong className="differs-label">{t("lab.differs")}</strong> : <span className="muted">{t("lab.same")}</span>}</td>}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Observed({ kind, w }: { kind: string; w: ShownWitness }) {
  const { t } = useI18n();
  const role = roles(kind, w.inputs.length);
  const err = role.mayFail ? runtimeError(w.observed) : null;
  if (w.observed === null || w.observed === undefined) return null;
  return (
    <div>
      <h4>{t(role.observed)}</h4>
      {err ? (
        <div className="error"><strong>{t("lab.runtimeError")}</strong> <code>{err.code}</code> {err.at && <code className="muted">{err.at}</code>} {err.message}</div>
      ) : (
        <WitnessTable inputs={[w.observed]} headers={[t("lab.value")]} />
      )}
    </div>
  );
}

function OneWitness({ kind, w }: { kind: string; w: ShownWitness }) {
  const { t } = useI18n();
  const role = roles(kind, w.inputs.length);
  const headers = w.inputs.map((_, i) => t(role.inputs[i] ?? "lab.source"));
  return (
    <section className={`panel lab-witness lab-${w.source}`} aria-label={w.source === "solver" ? t("lab.solverWitness") : t("lab.empiricalWitness")}>
      <h3>{w.source === "solver" ? t("lab.solverWitness") : t("lab.empiricalWitness")}</h3>
      <p className="muted small">{w.source === "solver" ? t("lab.replayedSolver") : t("lab.replayedSampling")}</p>
      <p><strong>{t("lab.explanation")}:</strong> {w.explanation}</p>
      <div className="flow">
        <div>
          <h4>{kind === "collision" ? t("lab.inputsCollision") : t("lab.inputs")}</h4>
          <WitnessTable inputs={w.inputs} headers={headers} />
        </div>
        <Observed kind={kind} w={w} />
      </div>
      {(kind === "roundtrip_left" || kind === "lens_get_put") && <p className="muted small">{t("lab.forwardNotReported")}</p>}
    </section>
  );
}

export function Repairs({ repairs }: { repairs: Json[] }) {
  const { t } = useI18n();
  if (repairs.length === 0) return null;
  return (
    <section aria-labelledby="repairs" className="panel">
      <h3 id="repairs">{t("repair.title")}</h3>
      <p className="muted">{t("repair.help")}</p>
      <ul className="repairs">
        {repairs.map((r, i) => (
          <li key={i}>
            <p>{r.summary}</p>
            <div>
              {r.weakensContract && <span className="chip chip-warn">{t("repair.weakens")}</span>}
              {r.requiresReview && <span className="chip">{t("repair.review")}</span>}
              {r.requiresRerun && <span className="chip">{t("repair.rerun")}</span>}
            </div>
            <pre className="witness" tabIndex={0} aria-label={r.summary}>{r.patch}</pre>
            <CopyButton text={String(r.patch ?? "")} label={t("repair.copyLabel")} />
          </li>
        ))}
      </ul>
    </section>
  );
}

export function CounterexampleLab({ job, obligationId, caps }: { job: Json; obligationId: string; caps?: Json }) {
  const { t } = useI18n();
  const report = job.result?.report;
  const r: Json | undefined = (report?.results ?? []).find((x: Json) => x.id === obligationId);
  if (!r) return <p role="status">{t("lab.notFound")}</p>;
  const v = rowView(r);
  const ws = shownWitnesses(r);
  const kind = String(r.kind ?? "");
  const repairs = (job.result?.repairs ?? []).filter((x: Json) => x.obligation === r.id);
  return (
    <>
      <p><Link href={`/jobs/${job.id}`}>{t("lab.back")}</Link></p>
      <h1>{t("lab.title")} <code className="h1-code">{r.id}</code></h1>
      <p>
        <Status s={r.status} /> · {hasKey(`kind.${kind}`) ? t(`kind.${kind}`) : kind}
        {ws.some((w) => w.source === "solver") && <> · <span className="t-COUNTEREXAMPLE">{t("lab.effect")}</span></>}
      </p>
      {ws.length === 0 && <p role="status">{t("lab.noWitness")}</p>}
      {ws.map((w, i) => <OneWitness key={i} kind={kind} w={w} />)}
      <section aria-labelledby="scope" className="panel">
        <h3 id="scope">{t("lab.scope")}</h3>
        {v.narrowed.length + v.overApproximated.length + (report?.narrowedScope?.length ?? 0) === 0 && <p className="muted">{t("lab.scopeFull")}</p>}
        {v.narrowed.length > 0 && <><strong>{t("job.rowNarrowed")}</strong><ul>{v.narrowed.map((n, i) => <li key={i}>{n}</li>)}</ul></>}
        {v.overApproximated.length > 0 && <><strong>{t("job.rowOverApprox")}</strong><ul>{v.overApproximated.map((n, i) => <li key={i}>{n}</li>)}</ul></>}
        {report?.narrowedScope?.length > 0 && <><strong>{t("job.narrowedScope")}</strong><ul>{report.narrowedScope.map((n: string, i: number) => <li key={i}>{n}</li>)}</ul></>}
        {report?.assumptions?.length > 0 && <><strong>{t("job.assumptions")}</strong><ul>{report.assumptions.map((a: string, i: number) => <li key={i}>{a}</li>)}</ul></>}
      </section>
      <ProfilePanel profile={report?.profile} def={caps?.defaultProfile} />
      <Repairs repairs={repairs} />
    </>
  );
}
