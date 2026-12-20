"use client";
// Obligations dashboard (spec §3): status by theorem and scope, proof domain limits and
// assumptions, the unsupported fragment, and the obligation plan before a run.
import Link from "next/link";
import { useState } from "react";
import { counts, groupByKind, PROFILE_FIELDS, rowView, STATUSES } from "@/lib/obligations";
import { checkProfile, MAX_VERIFY_SAMPLES } from "@/lib/profile";
import { shownWitnesses } from "@/lib/witness";
import { hasKey, useI18n } from "@/lib/i18n";
import { usePlan } from "@/lib/queries";
import { ErrorBox } from "../ui";
import { WitnessTable } from "./Witness";
export { ProfilePanel } from "./Profile";

type Json = Record<string, any>;

const countKey: Record<string, keyof ReturnType<typeof counts>> = {
  PROVED: "proved", COUNTEREXAMPLE: "counterexample", UNKNOWN: "unknown", NOT_APPLICABLE: "notApplicable", INVALID_DOMAIN: "invalidDomain",
};

export const rowId = (id: string) => `ob-${id.replace(/[^A-Za-z0-9_-]/g, "_")}`;

/** Per-status counts; each count links to the first row with that status once rows exist. */
export function StatusSummary({ results, live }: { results: Json[]; live?: Record<string, string> }) {
  const { t } = useI18n();
  const rows = results.length ? results : Object.entries(live ?? {}).map(([id, status]) => ({ id, status }));
  const c = counts(rows);
  const first = (s: string) => results.find((r) => r.status === s && rowView(r).className === `t-${s}`);
  const items: Array<{ key: string; n: number; label: string; target?: Json }> = [
    ...STATUSES.map((s) => ({ key: s, n: c[countKey[s]], label: t(`status.${s}`), target: first(s) })),
    { key: "PROVED_SCOPED", n: c.provedScoped, label: t("status.PROVED_SCOPED"), target: results.find((r) => rowView(r).className === "t-PROVED-scoped") },
  ].filter((x) => x.n > 0);
  if (items.length === 0) return null;
  return (
    <ul className="summary" aria-label={t("job.summary")}>
      {items.map((x) => (
        <li key={x.key}>
          {x.target ? <a href={`#${rowId(x.target.id)}`} className={`t-${x.key === "PROVED_SCOPED" ? "PROVED-scoped" : x.key}`}>{x.n} {x.label}</a> : <span className={`t-${x.key === "PROVED_SCOPED" ? "PROVED-scoped" : x.key}`}>{x.n} {x.label}</span>}
        </li>
      ))}
      {(c.testedPass > 0 || c.testedFail > 0) && <li className="muted">{t("job.sampledCounts", { pass: c.testedPass, fail: c.testedFail })}</li>}
    </ul>
  );
}

/** Certified versus runtime-only operations (GET /capabilities proofFragment). */
export function ProofFragment({ caps }: { caps?: Json }) {
  const { t } = useI18n();
  const f = caps?.proofFragment;
  if (!f) return null;
  return (
    <details id="proof-fragment" className="panel">
      <summary>{t("job.proofFragment")}</summary>
      <p className="muted">{t("job.proofFragmentHelp")}</p>
      <p><strong>{t("job.certified")}:</strong> {(f.certified ?? []).map((o: string) => <code key={o} className="op">{o}</code>)}</p>
      <p><strong>{t("job.runtimeOnly")}:</strong> {(f.runtimeOnly ?? []).map((o: string) => <code key={o} className="op">{o}</code>)}</p>
    </details>
  );
}

function kindTitle(t: (k: string) => string, kind: string) {
  return hasKey(`kind.${kind}`) ? t(`kind.${kind}`) : kind;
}

/** Obligation results grouped by theorem, with scope markers and links to the Counterexample Lab. */
export function ObligationGroups({ jobId, results }: { jobId: string; results: Json[] }) {
  const { t } = useI18n();
  return (
    <>
      {groupByKind(results).map((g) => (
        <section key={g.kind} aria-labelledby={`kind-${g.kind}`}>
          <h3 id={`kind-${g.kind}`}>{kindTitle(t, g.kind)} <span className="muted mono">{g.kind}</span></h3>
          {hasKey(`kindHelp.${g.kind}`) && <p className="muted">{t(`kindHelp.${g.kind}`)}</p>}
          <table>
            <thead>
              <tr>
                <th scope="col">{t("job.colObligation")}</th>
                <th scope="col">{t("job.state")}</th>
                <th scope="col">{t("job.empirical")}</th>
                <th scope="col">{t("job.colMs")}</th>
              </tr>
            </thead>
            <tbody>
              {g.results.map((r) => {
                const v = rowView(r);
                const ws = shownWitnesses(r);
                return (
                  <tr key={r.id} id={rowId(r.id)}>
                    <td>
                      <code>{r.id}</code>{v.stage !== null && <span className="muted"> · {t("job.stage", { n: v.stage })}</span>}
                      {r.reason && <div className="muted small">{r.reason}</div>}
                      {r.status === "UNKNOWN" && <div className="small"><a href="#proof-fragment">{t("job.unknownFragment")}</a></div>}
                      {v.narrowed.length > 0 && (
                        <div className="marker" role="note"><strong>{t("job.rowNarrowed")}</strong><ul>{v.narrowed.map((n, i) => <li key={i}>{n}</li>)}</ul></div>
                      )}
                      {v.overApproximated.length > 0 && (
                        <div className="marker marker-info" role="note"><strong>{t("job.rowOverApprox")}</strong><ul>{v.overApproximated.map((n, i) => <li key={i}>{n}</li>)}</ul></div>
                      )}
                      {ws.length > 0 && (
                        <div className="small">
                          <Link href={`/jobs/${jobId}/witness/${encodeURIComponent(r.id)}`}>{r.status === "COUNTEREXAMPLE" ? t("job.openLab") : t("job.openLabEmpirical")}</Link>
                        </div>
                      )}
                      {r.status !== "COUNTEREXAMPLE" && r.witness?.validated && r.kind === "domain_sat" && (
                        <details><summary>{t("job.example")}</summary><ExampleInputs inputs={r.witness.inputs} /></details>
                      )}
                    </td>
                    <td><span className={`badge ${v.className}`}>{t(v.statusKey)}</span>{v.scoped && <span className="chip chip-warn">{t("job.scopeChip")}</span>}</td>
                    <td>{r.empirical ? <>{hasKey(`empirical.${r.empirical.status}`) ? t(`empirical.${r.empirical.status}`) : r.empirical.status} <span className="muted">({t("job.samples", { n: r.empirical.samples })})</span></> : "—"}</td>
                    <td className="mono">{r.elapsedMs}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>
      ))}
    </>
  );
}

function ExampleInputs({ inputs }: { inputs: unknown[] }) {
  const { t } = useI18n();
  return <WitnessTable inputs={inputs ?? []} headers={(inputs ?? []).map(() => t("lab.source"))} />;
}

/** The obligations a verification of this version will check, before running it. */
export function PlanPanel({ versionId }: { versionId: string }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const plan = usePlan(versionId, open);
  return (
    <details className="panel" onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary>{t("plan.title")}</summary>
      {plan.error ? <ErrorBox error={plan.error} /> : !plan.data ? (open ? <p className="muted">{t("common.loading")}</p> : null) : (
        <div>
          <p className="muted">{t("plan.help", { mode: plan.data.mode })}</p>
          <ol className="plan">{(plan.data.obligations ?? []).map((o: string) => <li key={o}><code>{o}</code></li>)}</ol>
          {plan.data.assumptions?.length > 0 && <><strong>{t("job.assumptions")}</strong><ul>{plan.data.assumptions.map((a: string, i: number) => <li key={i}>{a}</li>)}</ul></>}
          <p className="muted">{t("plan.profile", { v: PROFILE_FIELDS.map((f) => `${t(`profile.${f}`)} ${plan.data.defaultProfile?.[f] ?? "—"}`).join(" · ") })}</p>
        </div>
      )}
    </details>
  );
}

/** Verify with a bounded, user-selected proof profile (validated against the server ceiling). */
export function VerifyForm({ caps, onVerify, busy }: { caps?: Json; onVerify: (body: { profile: Json; samples: number }) => void; busy?: boolean }) {
  const { t } = useI18n();
  const def: Json = caps?.defaultProfile ?? {};
  const ceiling: Json = caps?.profileCeiling ?? {};
  const [p, setP] = useState<Record<string, string>>({});
  const [samples, setSamples] = useState("2000");
  const values = Object.fromEntries(PROFILE_FIELDS.map((f) => [f, Number(p[f] ?? def[f])])) as Record<string, number>;
  const check = checkProfile(values, ceiling, def, Number(samples));
  const err = (f: string) => check.errors.find((e) => e.field === f);
  return (
    <details className="panel">
      <summary>{t("verify.custom")}</summary>
      <form
        onSubmit={(e) => { e.preventDefault(); if (check.errors.length === 0) onVerify({ profile: values, samples: Number(samples) }); }}
        className="grid-form"
        noValidate
      >
        <p className="muted">{t("verify.help")}</p>
        {PROFILE_FIELDS.map((f) => (
          <label key={f}>
            {t(`profile.${f}`)} <span className="muted">({t("verify.max", { max: String(ceiling[f] ?? "—") })})</span>
            <input type="number" inputMode="numeric" min={1} max={ceiling[f]} value={p[f] ?? String(def[f] ?? "")} onChange={(e) => setP({ ...p, [f]: e.target.value })}
              aria-invalid={!!err(f)} aria-describedby={err(f) ? `err-${f}` : undefined} />
            {err(f) && <span className="field-error" id={`err-${f}`}>{t(err(f)!.key, err(f)!.vars)}</span>}
          </label>
        ))}
        <label>
          {t("verify.samples")} <span className="muted">({t("verify.max", { max: String(MAX_VERIFY_SAMPLES) })})</span>
          <input type="number" inputMode="numeric" min={0} max={MAX_VERIFY_SAMPLES} value={samples} onChange={(e) => setSamples(e.target.value)}
            aria-invalid={!!err("samples")} aria-describedby={err("samples") ? "err-samples" : undefined} />
          {err("samples") && <span className="field-error" id="err-samples">{t(err("samples")!.key, err("samples")!.vars)}</span>}
        </label>
        {check.custom.length > 0 && <p className="scope" role="note">{t("job.notUniversal")}</p>}
        {check.narrowsDomain && <p className="scope" role="note">{t("verify.narrows")}</p>}
        <div><button type="submit" disabled={busy || check.errors.length > 0}>{t("verify.run")}</button></div>
      </form>
    </details>
  );
}
