"use client";
// Contract editor (spec §3 "Policy/Complement editor for allowed loss, equivalence, residual
// storage rights and retention"; CL-FR-10, CL-FR-18). It edits the contract of one mapping
// revision, shows what the change weakens compared with the approved version while typing,
// and saves a new revision. It never approves anything.
import Link from "next/link";
import { useMemo, useState } from "react";
import { api, ApiError } from "@/lib/api";
import { changedSections, contractDiff, contractOf, contractProblems, fieldPaths, savedAsIntended, SEVERITIES, specWith, type Contract, type Preserved } from "@/lib/contract";
import { replaceSections } from "@/lib/contractText";
import type { Diag } from "@/lib/diagnostics";
import { useI18n } from "@/lib/i18n";
import { keys, useProject, useSchemaRevision } from "@/lib/queries";
import { useGovAction, usePolicy } from "@/lib/queries.gov";
import { CheckResult } from "../Diagnostics";
import { Chip, ErrorBox } from "../../ui";
import { ChangeList, Reviewers } from "./shared";

type Json = Record<string, any>;

const lines = (s: string) => s.split("\n").map((x) => x.trim()).filter(Boolean);

/** Equivalence classes, tolerance and rationale of one preserved path. */
function PreservedEditor({ p, onChange }: { p: Preserved; onChange: (p: Preserved) => void }) {
  const { t } = useI18n();
  return (
    <fieldset>
      <legend><code>{p.path}</code></legend>
      <div className="equiv">
        {p.equiv.map((c, i) => (
          <ClassEditor key={i} n={i + 1} path={p.path} values={c} onChange={(v) => onChange({ ...p, equiv: p.equiv.map((x, j) => (j === i ? v : x)) })} onRemove={() => onChange({ ...p, equiv: p.equiv.filter((_, j) => j !== i) })} />
        ))}
        <button type="button" className="quiet small" onClick={() => onChange({ ...p, equiv: [...p.equiv, []] })}>{t("policy.addClass")}<span className="sr-only"> {p.path}</span></button>
      </div>
      <div className="row" style={{ marginTop: 8 }}>
        <label>{t("policy.tolerance")}<input value={p.tolerance} inputMode="decimal" onChange={(e) => onChange({ ...p, tolerance: e.target.value.trim() })} /></label>
        <label style={{ flex: 1, minWidth: 220 }}>{t("policy.why")}<input value={p.rationale} onChange={(e) => onChange({ ...p, rationale: e.target.value })} /></label>
      </div>
    </fieldset>
  );
}

function ClassEditor({ n, path, values, onChange, onRemove }: { n: number; path: string; values: string[]; onChange: (v: string[]) => void; onRemove: () => void }) {
  const { t } = useI18n();
  const [text, setText] = useState(values.join("\n"));
  return (
    <div>
      <label>{t("policy.classValues", { n })}<textarea className="values-list" aria-label={t("policy.classOf", { n, path })} value={text} spellCheck={false} onChange={(e) => { setText(e.target.value); onChange(lines(e.target.value)); }} /></label>
      <button type="button" className="link small" onClick={onRemove}>{t("policy.removeClass")}<span className="sr-only"> {n} ({path})</span></button>
    </div>
  );
}

/** The spec entity a mapping reads: `schema#Entity`, or the only one. */
function entityOf(ref: unknown, ir: Json | undefined): string {
  const named = typeof ref === "string" ? ref.split("#")[1] : (ref as Json | undefined)?.entity;
  return named ?? Object.keys(ir?.entities ?? {})[0] ?? "";
}

export function ContractEditor({ mapping, revision, approved, approvedSpec, canWrite, onSaved }: {
  mapping: Json;
  revision: Json;
  /** The approved version the contract is compared with, and its spec. */
  approved: Json | null;
  approvedSpec: Json | null;
  canWrite: boolean;
  onSaved: (revision: Json, asIntended: boolean) => void;
}) {
  const { t } = useI18n();
  const spec: Json = revision.spec;
  const original = useMemo(() => contractOf(spec), [spec]);
  const [c, setC] = useState<Contract>(original);
  const [extra, setExtra] = useState("");
  const [extraPaths, setExtraPaths] = useState<string[]>([]);
  const project = useProject(mapping.projectId);
  const policy = usePolicy(mapping.projectId);
  const schema = useSchemaRevision(revision.sourceSchemaRevisionId);
  const [diags, setDiags] = useState<Diag[] | null>(null);

  const fields = useMemo(() => fieldPaths(schema.data?.ir, entityOf(spec.source, schema.data?.ir)), [schema.data, spec.source]);
  const used = [...c.preserve.map((p) => p.path), ...c.allow, ...c.prohibited, ...(c.complement?.fields ?? []), ...original.preserve.map((p) => p.path), ...original.allow, ...original.prohibited, ...(original.complement?.fields ?? []), ...extraPaths];
  const rows = [...fields, ...[...new Set(used)].filter((p) => !fields.some((f) => f.path === p)).map((path) => ({ path, annotations: {} as Json, leaf: true }))];

  const set = (patch: Partial<Contract>) => { setC((x) => ({ ...x, ...patch })); setDiags(null); };
  const toggle = (list: string[], p: string, on: boolean) => (on ? [...list.filter((x) => x !== p), p] : list.filter((x) => x !== p));
  const setComplementField = (p: string, on: boolean) => {
    const fieldsNow = toggle(c.complement?.fields ?? [], p, on);
    const k = c.complement ?? original.complement ?? { fields: [], key: "", allowSensitive: false, ttlSeconds: "" };
    set({ complement: fieldsNow.length ? { ...k, fields: fieldsNow } : null });
  };
  const loss = (p: string) => (c.prohibited.includes(p) ? "prohibited" : c.allow.includes(p) ? "allowed" : "undeclared");

  const sections = changedSections(original, c);
  const changed = Object.keys(sections).length > 0;
  const edit = changed ? replaceSections(revision.text, sections) : null;
  const problems = contractProblems(c);
  const diff = contractDiff(approvedSpec, specWith(spec, c));
  const weak = diff.filter((d) => d.effect === "weakens").length;
  const pii = (c.complement?.fields ?? []).filter((p) => fields.some((f) => f.path === p && f.annotations?.pii));
  const body = () => ({ text: edit?.ok ? edit.text : revision.text });

  const check = useGovAction(() => api("POST", `/v1/mappings/${mapping.id}/validate`, body()));
  const save = useGovAction(() => api("POST", `/v1/mappings/${mapping.id}/revisions`, body()), () => [keys.mappingRevisions(mapping.id), keys.mapping(mapping.id)]);
  const error = save.error ?? check.error;
  const fromError = error instanceof ApiError && error.errors.length ? (error.errors as Diag[]) : null;
  const ready = changed && edit?.ok === true && problems.length === 0;

  // Awaited rather than given to `mutate`: the new revision replaces this editor before the
  // per-call callbacks would run.
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      const r: Json = await save.mutateAsync(undefined);
      onSaved(r, savedAsIntended(spec, c, r.spec ?? {}));
    } catch { /* shown through save.error */ }
  };

  return (
    <div className="split">
      <form onSubmit={submit}>
        <fieldset disabled={!canWrite} style={{ border: 0, padding: 0, margin: 0, minWidth: 0 }}>
          <h2 className="first">{t("policy.fieldsTitle")}</h2>
          <p className="muted small">{t("policy.fieldsHelp")}</p>
          <ErrorBox error={schema.error} />
          <div className="scroll-x" role="region" aria-label={t("policy.fieldsTitle")} tabIndex={0}>
            <table className="matrix">
              <thead><tr><th scope="col">{t("policy.field")}</th><th scope="col" className="mid">{t("policy.preserve")}</th><th scope="col">{t("policy.loss")}</th><th scope="col">{t("policy.severity")}</th><th scope="col" className="mid">{t("policy.inComplement")}</th></tr></thead>
              <tbody>
                {rows.map(({ path, annotations }) => {
                  const l = loss(path);
                  return (
                    <tr key={path}>
                      <th scope="row"><code>{path}</code>{annotations?.pii && <Chip text={t("chip.pii")} tone="pii" />}{annotations?.identity && <Chip text={t("chip.identity")} />}</th>
                      <td className="mid"><input type="checkbox" aria-label={t("policy.preserveField", { path })} checked={c.preserve.some((p) => p.path === path)}
                        onChange={(e) => set({ preserve: e.target.checked ? [...c.preserve, original.preserve.find((p) => p.path === path) ?? { path, equiv: [], tolerance: "", rationale: "" }] : c.preserve.filter((p) => p.path !== path) })} /></td>
                      <td><select aria-label={t("policy.lossField", { path })} value={l} onChange={(e) => set({ allow: toggle(c.allow, path, e.target.value === "allowed"), prohibited: toggle(c.prohibited, path, e.target.value === "prohibited") })}>
                        {["undeclared", "allowed", "prohibited"].map((x) => <option key={x} value={x}>{t(`policy.lossState.${x}`)}</option>)}
                      </select></td>
                      <td>{l !== "undeclared" && <select aria-label={t("policy.severityField", { path })} value={c.severity[path] ?? ""} onChange={(e) => set({ severity: { ...c.severity, [path]: e.target.value } })}>
                        <option value="">{t("policy.severityNone")}</option>
                        {SEVERITIES.map((s) => <option key={s} value={s}>{t(`policy.severityLevel.${s}`)}</option>)}
                      </select>}</td>
                      <td className="mid"><input type="checkbox" aria-label={t("policy.complementField", { path })} checked={!!c.complement?.fields.includes(path)} onChange={(e) => setComplementField(path, e.target.checked)} /></td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          <div className="row" style={{ marginTop: 10 }}>
            <label>{t("policy.otherPath")}<input value={extra} onChange={(e) => setExtra(e.target.value)} spellCheck={false} /></label>
            <button type="button" className="quiet" disabled={!extra.trim()} onClick={() => { setExtraPaths([...extraPaths, extra.trim()]); setExtra(""); }}>{t("policy.addPath")}</button>
          </div>

          <h2>{t("policy.equivTitle")}</h2>
          <p className="muted small">{t("policy.equivHelp")}</p>
          {c.preserve.length === 0 && <p className="muted">{t("policy.nothingPreserved")}</p>}
          {c.preserve.map((p) => {
            const plain = !p.equiv.length && !p.tolerance && !p.rationale;
            const ed = <PreservedEditor p={p} onChange={(n) => set({ preserve: c.preserve.map((x) => (x.path === p.path ? n : x)) })} />;
            return plain && !original.preserve.find((o) => o.path === p.path)?.equiv.length ? <details key={p.path} className="panel"><summary><code>{p.path}</code> <span className="muted small">{t("policy.exact")}</span></summary>{ed}</details> : <div key={p.path}>{ed}</div>;
          })}

          <h2>{t("policy.lossTitle")}</h2>
          <div className="grid-form">
            <label>{t("policy.lossWhy")}<textarea className="short" value={c.rationale} onChange={(e) => set({ rationale: e.target.value })} /></label>
            <label>{t("policy.reviewer")}<input value={c.reviewer} onChange={(e) => set({ reviewer: e.target.value })} aria-describedby="reviewer-help" /></label>
            <p className="why" id="reviewer-help">{t("policy.reviewerHelp")}</p>
          </div>

          <h2>{t("policy.complementTitle")}</h2>
          <p className="muted small">{t("policy.complementHelp")}</p>
          <div className="grid-form">
            <label className="check"><input type="checkbox" checked={c.complementStorage} onChange={(e) => set({ complementStorage: e.target.checked })} />{t("policy.complementStorage")}</label>
            {c.complement ? (
              <>
                <div className="row">
                  <label>{t("policy.complementKey")}
                    <select value={c.complement.key} onChange={(e) => set({ complement: { ...c.complement!, key: e.target.value } })}>
                      <option value="">—</option>
                      {rows.map((r) => <option key={r.path} value={r.path}>{r.path}</option>)}
                    </select>
                  </label>
                  <label>{t("policy.complementTtl")}<input inputMode="numeric" value={c.complement.ttlSeconds} onChange={(e) => set({ complement: { ...c.complement!, ttlSeconds: e.target.value.trim() } })} /></label>
                </div>
                <label className="check"><input type="checkbox" checked={c.complement.allowSensitive} onChange={(e) => set({ complement: { ...c.complement!, allowSensitive: e.target.checked } })} />{t("policy.allowSensitive")}</label>
                {pii.length > 0 && !c.complement.allowSensitive && <p className="marker">{t("policy.piiInComplement", { paths: pii.join(", ") })}</p>}
              </>
            ) : <p className="muted small">{t("policy.noComplement")}</p>}
          </div>
        </fieldset>

        {problems.length > 0 && <div className="error" role="alert"><strong>{t("policy.fixFirst")}</strong><ul>{problems.map((p, i) => <li key={i}>{t(p.key, p.vars)}</li>)}</ul></div>}
        {edit && !edit.ok && <div className="error" role="alert">{t(edit.key)} <Link href={`/mappings/${mapping.id}`}>{t("policy.openText")}</Link></div>}
        {!canWrite && <p className="why" role="note">{t("policy.needWriter")}</p>}
        <div className="row" style={{ marginTop: 16 }}>
          <button type="button" className="quiet" disabled={!edit?.ok || check.isPending} onClick={() => check.mutate(undefined, { onSuccess: (r: Json) => setDiags(r.diagnostics ?? []) })}>{t("mapping.check")}</button>
          <button type="submit" disabled={!ready || !canWrite || save.isPending}>{t("mapping.saveRevision")}</button>
          <button type="button" className="link" disabled={!changed} onClick={() => { setC(original); setDiags(null); }}>{t("policy.discard")}</button>
        </div>
        <p className="why">{t("policy.saveHelp")}</p>
        <ErrorBox error={error} />
        {(diags ?? fromError) && <CheckResult diagnostics={(diags ?? fromError)!} />}
      </form>

      <section aria-labelledby="impact-h">
        <h2 id="impact-h" className="first">{t("policy.impactTitle")}</h2>
        <p className="muted small">{approved ? t("policy.comparedWith", { n: approved.revision }) : t("policy.neverApproved")}</p>
        <p role="status" className={weak ? "scope" : "muted"} data-weakens={weak}>
          {weak ? <strong>{t("policy.weakensCount", { n: weak })}</strong> : t("policy.weakensNothing")}
        </p>
        {weak > 0 && <Reviewers project={project.data} policy={policy.data} />}
        <ChangeList changes={diff} label={t("policy.impactTitle")} />
        {edit?.ok && (
          <details className="panel">
            <summary>{t("policy.resultText")}</summary>
            <pre className="witness text-preview" tabIndex={0} aria-label={t("policy.resultText")}>{edit.text}</pre>
          </details>
        )}
        {edit?.ok && edit.lostComments.length > 0 && <div className="marker" role="note">{t("policy.lostComments")}<ul>{edit.lostComments.map((x, i) => <li key={i}><code>{x}</code></li>)}</ul></div>}
      </section>
    </div>
  );
}
