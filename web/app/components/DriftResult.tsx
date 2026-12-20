"use client";
// Result of a drift check (CL-FR-26, CL-NFR-17): changes by severity, the mapping versions and
// obligations they touch, and the results the check marked stale.
import Link from "next/link";
import { useState } from "react";
import { bySeverity, impactClass, impactCounts, impactOf, type Impact } from "@/lib/drift";
import { hasKey, useI18n } from "@/lib/i18n";
import { stringify } from "@/lib/json";
import { useJobDetails, useVerdictContext } from "@/lib/queries";
import { useVersionDocs } from "@/lib/queries.flow";
import { displayVerdict } from "@/lib/verdict";
import { VerdictBadge } from "../ui";
import { Pager, usePage } from "./Pager";

type Json = Record<string, any>;

function Kind({ kind }: { kind: string }) {
  const { t } = useI18n();
  return hasKey(`drift.kind.${kind}`) ? <>{t(`drift.kind.${kind}`)}</> : <code>{kind}</code>;
}

/** An exact before/after value; null means that side has none. */
function Value({ v }: { v: unknown }) {
  const { t } = useI18n();
  return v === null || v === undefined ? <span className="muted">{t("drift.none")}</span> : <code className="value">{stringify(v)}</code>;
}

function FieldName({ c }: { c: Json }) {
  const { t } = useI18n();
  return <><code className="value">{c.path || t("drift.wholeEntity")}</code><div className="muted small">{c.entity}</div></>;
}

/** Every change of the diff, worst severity first. */
export function Changes({ changes }: { changes: Json[] }) {
  const { t } = useI18n();
  const [filter, setFilter] = useState<"" | Impact>("");
  const counts = impactCounts(changes);
  const p = usePage(bySeverity(filter ? changes.filter((c) => impactOf(c) === filter) : changes), 25);
  const counted = (c: { impact: Impact; n: number }) => t("drift.filterOne", { impact: t(`drift.impact.${c.impact}`), n: c.n });
  if (changes.length === 0) return <p>{t("drift.noChanges")}</p>;
  return (
    <>
      <ul className="summary" aria-label={t("drift.changes")}>{counts.map((c) => <li key={c.impact} className={impactClass[c.impact]}>{counted(c)}</li>)}</ul>
      <p className="muted small">{t("drift.changesHelp")}</p>
      <div className="row">
        <label>{t("drift.filter")}
          <select value={filter} onChange={(e) => { setFilter(e.target.value as "" | Impact); p.setPage(0); }}>
            <option value="">{t("drift.filterAll", { n: changes.length })}</option>
            {counts.map((c) => <option key={c.impact} value={c.impact}>{counted(c)}</option>)}
          </select>
        </label>
      </div>
      <table className="cards" aria-label={t("drift.changes")}>
        <thead>
          <tr>
            <th scope="col">{t("drift.colPath")}</th>
            <th scope="col">{t("drift.colImpact")}</th>
            <th scope="col">{t("drift.colChange")}</th>
            <th scope="col">{t("drift.colBefore")}</th>
            <th scope="col">{t("drift.colAfter")}</th>
          </tr>
        </thead>
        <tbody>
          {p.rows.map((c, i) => (
            <tr key={`${p.page}-${i}`}>
              <th scope="row"><FieldName c={c} /></th>
              <td data-col={t("drift.colImpact")}><span className={`badge ${impactClass[impactOf(c)]}`}>{t(`drift.impact.${impactOf(c)}`)}</span></td>
              <td data-col={t("drift.colChange")}><Kind kind={String(c.kind)} /></td>
              <td data-col={t("drift.colBefore")}><Value v={c.before} /></td>
              <td data-col={t("drift.colAfter")}><Value v={c.after} /></td>
            </tr>
          ))}
        </tbody>
      </table>
      <Pager {...p} label={t("drift.changes")} />
    </>
  );
}

function StaleResults({ a, label }: { a: Json; label: string }) {
  const { t } = useI18n();
  const ctx = useVerdictContext();
  const items = [...(a.staleJobs ?? []).map((id: string) => ({ id, job: true })), ...(a.staleBundles ?? []).map((id: string) => ({ id, job: false }))];
  const p = usePage(items, 10);
  const jobs = useJobDetails(p.rows.filter((x) => x.job).map((x) => x.id));
  const byId = new Map<string, Json>(jobs.filter((j) => j.data).map((j) => [j.data.id, j.data]));
  if (items.length === 0) return <p className="muted">{t("drift.staleNone")}</p>;
  return (
    <>
      <ul className="list">
        {p.rows.map((x) => {
          const job = byId.get(x.id);
          const v = job?.result?.verdict ? displayVerdict(job, ctx) : null;
          return (
            <li key={x.id}>
              {x.job ? <Link href={`/jobs/${x.id}`}>{t("drift.staleJob", { id: x.id })}</Link> : <span>{t("drift.staleBundle")} <code>{x.id}</code></span>}
              {v?.kind === "stale" ? <VerdictBadge v={v} /> : <span className="badge v-stale">{t("drift.stale")}</span>}
            </li>
          );
        })}
      </ul>
      <Pager {...p} label={`${t("drift.staleProofs")}, ${label}`} />
    </>
  );
}

function Impacted({ a, mapping }: { a: Json; mapping: string }) {
  const { t } = useI18n();
  const list: Json[] = a.impactedObligations ?? [];
  // What breaks this mapping comes first, then the severity of the schema change.
  const p = usePage(bySeverity(list).sort((x, y) => Number(!!y.breaking) - Number(!!x.breaking)), 10);
  if (list.length === 0) return null;
  const label = t("drift.impactedCaption", { mapping });
  return (
    <>
      <h4>{t("drift.impacted")}</h4>
      <table className="cards" aria-label={label}>
        <thead>
          <tr>
            <th scope="col">{t("drift.colPath")}</th>
            <th scope="col">{t("drift.colChange")}</th>
            <th scope="col">{t("drift.role")}</th>
            <th scope="col">{t("drift.colObligations")}</th>
            <th scope="col">{t("drift.colNodes")}</th>
          </tr>
        </thead>
        <tbody>
          {p.rows.map((o, i) => (
            <tr key={`${p.page}-${i}`}>
              <th scope="row"><FieldName c={o} /></th>
              <td data-col={t("drift.colChange")}><Kind kind={String(o.kind)} />{o.breaking && <div className="badge t-COUNTEREXAMPLE">{t("drift.breakingHere")}</div>}</td>
              <td data-col={t("drift.role")}>{hasKey(`drift.role.${o.role}`) ? t(`drift.role.${o.role}`) : o.role}</td>
              <td data-col={t("drift.colObligations")}><ul className="plain-list">{(o.obligations ?? []).map((x: string) => <li key={x}><code>{x}</code></li>)}</ul></td>
              <td data-col={t("drift.colNodes")}><ul className="plain-list">{(o.nodes ?? []).map((n: Json, k: number) => <li key={k}><code>{n.output}</code><div><code className="muted value">{n.at}</code></div></li>)}</ul></td>
            </tr>
          ))}
        </tbody>
      </table>
      <Pager {...p} label={label} />
    </>
  );
}

export function Affected({ check, from }: { check: Json; from: string }) {
  const { t } = useI18n();
  const list: Json[] = (check.affectedMappingVersions ?? []).slice().sort((a: Json, b: Json) => Number(b.status === "breaking") - Number(a.status === "breaking"));
  const p = usePage(list, 10);
  const docs = useVersionDocs(p.rows.map((a) => a.mappingVersionId));
  if (list.length === 0) return <p>{t("drift.affectedNone", { from })}</p>;
  return (
    <>
      <p className="scope" role="note">{t("drift.next")}</p>
      {p.rows.map((a, i) => {
        const v = docs[i]?.data;
        const mapping = a.mapping ?? v?.mappingName ?? a.mappingVersionId;
        const label = v ? t("drift.version", { mapping, n: v.revision }) : mapping;
        const breaking = a.status === "breaking";
        return (
          <section key={a.mappingVersionId} className="panel" aria-labelledby={`aff-${a.mappingVersionId}`}>
            <h3 id={`aff-${a.mappingVersionId}`}>{label}{" "}
              <span className={`badge ${breaking ? "t-COUNTEREXAMPLE" : "t-UNKNOWN"}`}>{breaking ? t("drift.status.breaking") : t("drift.status.reverify")}</span>
            </h3>
            {v && <p className="small"><Link href={`/mappings/${v.mappingId}`}>{t("drift.openMapping")}<span className="sr-only"> {label}</span></Link></p>}
            <h4>{t("drift.staleProofs")}</h4>
            <StaleResults a={a} label={label} />
            <Impacted a={a} mapping={label} />
          </section>
        );
      })}
      <Pager {...p} label={t("drift.affected")} />
    </>
  );
}
