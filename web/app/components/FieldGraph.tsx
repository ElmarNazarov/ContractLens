"use client";
// Field graph (spec §3 "side-by-side field graph"; CL-FR-32, CL-NFR-19): source fields on the
// left, target fields on the right, a line per dependency. Every field is a button that shows
// its path and obligations; the tables below hold the same information as text. States differ
// by label, sign and line style, not only by colour.
import Link from "next/link";
import { useId, useMemo, useState } from "react";
import { FIELD_STATES, MAX_LEAVES, stateCounts, type FieldGraph as Graph, type FieldObligation, type FieldState, type SourceRow, type TargetRow } from "@/lib/fieldGraph";
import { useI18n } from "@/lib/i18n";
import { rowId } from "./Obligations";
import { Pager, usePage } from "./Pager";

const ROW = 48;
/** Fields drawn per side; the tables list all of them. */
export const DRAWN = 200;
const DRAWN_EDGES = 2000;
const PAGE = 50;

const SIGN: Record<FieldState, string> = { preserved: "✓", equivalent: "≈", lossy: "✕", unproved: "?", allowed: "–", retained: "▣", used: "→", unmapped: "○" };

type Side = "source" | "target";
type Selected = { side: Side; i: number } | null;

function StateLabel({ state }: { state: FieldState }) {
  const { t } = useI18n();
  return <span className={`field-state g-${state}`}><span className="glyph" aria-hidden="true">{SIGN[state]}</span>{t(`graph.state.${state}`)}</span>;
}

function Obligation({ o, jobId }: { o: FieldObligation; jobId: string | null }) {
  const { t } = useI18n();
  return (
    <li>
      {jobId && o.statusKey ? <Link href={`/jobs/${jobId}#${rowId(o.id)}`}><code>{o.id}</code></Link> : <code>{o.id}</code>}{" "}
      <span className={`badge ${o.className}`}>{o.statusKey ? t(o.statusKey) : t("graph.notChecked")}</span>
      {o.reason && <div className="muted small">{o.reason}</div>}
      {jobId && o.witness && <div className="small"><Link href={`/jobs/${jobId}/witness/${encodeURIComponent(o.id)}`}>{t("graph.openWitness", { id: o.id })}</Link></div>}
    </li>
  );
}

function Obligations({ list, jobId }: { list: FieldObligation[]; jobId: string | null }) {
  const { t } = useI18n();
  if (list.length === 0) return <span className="muted">{t("graph.noObligation")}</span>;
  return <ul className="plain-list">{list.map((o) => <Obligation key={o.id} o={o} jobId={jobId} />)}</ul>;
}

function Targets({ row }: { row: SourceRow }) {
  const { t } = useI18n();
  if (row.targets.length === 0) return <span className="muted">{t("graph.nowhere")}</span>;
  return (
    <ul className="plain-list">
      {row.targets.map((x, i) => <li key={i}><code>{x.label}</code>{x.ops.length > 0 && <span className="muted small"> {t("graph.via", { ops: x.ops.join(" → ") })}</span>}</li>)}
    </ul>
  );
}

function Sources({ row }: { row: TargetRow }) {
  const { t } = useI18n();
  if (row.sources.length === 0) return <span className="muted">{row.written ? t("graph.constant") : t("graph.notWritten")}</span>;
  return <>{row.sources.map((s, i) => <span key={s}>{i > 0 && ", "}<code>{s}</code></span>)}</>;
}

function Why({ row }: { row: SourceRow }) {
  const { t } = useI18n();
  return row.whyKey ? <div className="muted small">{t(row.whyKey)}</div> : null;
}

function Picture({ g, selected, select }: { g: Graph; selected: Selected; select: (s: Selected) => void }) {
  const { t } = useI18n();
  const hs = useId();
  const ht = useId();
  const sources = g.sources.slice(0, DRAWN);
  const targets = g.targets.slice(0, DRAWN);
  const edges = g.edges.filter((e) => e.from < DRAWN && e.to < DRAWN).slice(0, DRAWN_EDGES);
  const height = Math.max(sources.length, targets.length, 1) * ROW;
  const on = (e: { from: number; to: number }) => !!selected && (selected.side === "source" ? e.from : e.to) === selected.i;
  const linked = new Set(edges.filter(on).map((e) => (selected?.side === "source" ? e.to : e.from)));
  const y = (i: number) => i * ROW + ROW / 2;
  const button = (side: Side, i: number, name: string, sign: string, sub: string, tone: string) => {
    const pressed = selected?.side === side && selected.i === i;
    const other = !!selected && selected.side !== side && linked.has(i);
    return (
      <button type="button" title={`${name}: ${sub}`} aria-pressed={pressed} className={`graph-field${other ? " linked" : ""}`} onClick={() => select(pressed ? null : { side, i })}>
        <span className={`glyph ${tone}`} aria-hidden="true">{sign}</span>
        <span className="mono">{name}</span>
        <span className={`sub ${tone}`}>{sub}</span>
      </button>
    );
  };
  return (
    <div className="graph" role="group" aria-label={t("graph.groupLabel")}>
      <h3 id={hs}>{t("graph.source")}</h3>
      <span />
      <h3 id={ht}>{t("graph.target")}</h3>
      <ul aria-labelledby={hs}>{sources.map((r, i) => <li key={r.label}>{button("source", i, r.label, SIGN[r.state], t(`graph.state.${r.state}`), `g-${r.state}`)}</li>)}</ul>
      <svg aria-hidden="true" viewBox={`0 0 100 ${height}`} preserveAspectRatio="none" style={{ height }}>
        {edges.map((e) => (
          <path key={`${e.from}-${e.to}`} d={`M0 ${y(e.from)} C50 ${y(e.from)} 50 ${y(e.to)} 100 ${y(e.to)}`} className={`g-${e.state}${selected ? (on(e) ? " strong" : " dim") : ""}`} />
        ))}
      </svg>
      <ul aria-labelledby={ht}>{targets.map((r, i) => <li key={r.label}>{button("target", i, r.label, r.written ? "←" : "○", r.written ? t("graph.written") : t("graph.notWritten"), r.written ? "g-used" : "g-unmapped")}</li>)}</ul>
    </div>
  );
}

function Detail({ g, selected, jobId }: { g: Graph; selected: Selected; jobId: string | null }) {
  const { t } = useI18n();
  const s = selected?.side === "source" ? g.sources[selected.i] : null;
  const x = selected?.side === "target" ? g.targets[selected.i] : null;
  return (
    <div className="panel graph-detail" role="status" aria-label={t("graph.details")}>
      {!s && !x && <p className="muted">{t("graph.choose")}</p>}
      {s && (
        <>
          <h3><code>{s.label}</code> <StateLabel state={s.state} /></h3>
          <Why row={s} />
          <div><strong>{t("graph.goesTo")}:</strong> <Targets row={s} /></div>
          <div><strong>{t("graph.colObligations")}:</strong> <Obligations list={s.obligations} jobId={jobId} /></div>
        </>
      )}
      {x && (
        <>
          <h3><code>{x.label}</code></h3>
          <div><strong>{t("graph.comesFrom")}:</strong> <Sources row={x} /></div>
        </>
      )}
    </div>
  );
}

/** Type and presence of a field, with the words of the schema viewer. */
function FieldType({ row }: { row: SourceRow | TargetRow }) {
  const { t } = useI18n();
  return <div className="muted small">{row.type} · {row.required ? t("chip.required") : t("chip.optional")}{row.nullable && <> · {t("chip.nullable")}</>}</div>;
}

export function FieldGraph({ graph: g, jobId }: { graph: Graph; jobId: string | null }) {
  const { t } = useI18n();
  const [selected, select] = useState<Selected>(null);
  const [filter, setFilter] = useState<"" | FieldState>("");
  const shown = useMemo(() => (filter ? g.sources.filter((r) => r.state === filter) : g.sources), [g, filter]);
  const src = usePage(shown, PAGE);
  const tgt = usePage(g.targets, PAGE);
  const counts = stateCounts(g.sources);
  return (
    <>
      <ul className="summary" aria-label={t("graph.summary")}>{counts.map((c) => <li key={c.state}>{c.n} <StateLabel state={c.state} /></li>)}</ul>
      {g.truncated && <p className="scope" role="note">{t("graph.truncated", { n: MAX_LEAVES })}</p>}
      <p className="small"><a href="#graph-table">{t("graph.skip")}</a></p>
      {(g.sources.length > DRAWN || g.targets.length > DRAWN) && <p className="muted small">{t("graph.cut", { n: DRAWN })}</p>}
      <Picture g={g} selected={selected} select={select} />
      <Detail g={g} selected={selected} jobId={jobId} />

      <h2 id="graph-table" tabIndex={-1}>{t("graph.sourceTable")}</h2>
      <div className="row">
        <label>{t("graph.filter")}
          <select value={filter} onChange={(e) => { setFilter(e.target.value as "" | FieldState); src.setPage(0); }}>
            <option value="">{t("graph.filterAll", { n: g.sources.length })}</option>
            {FIELD_STATES.flatMap((s) => counts.filter((c) => c.state === s)).map((c) => <option key={c.state} value={c.state}>{t("graph.filterOne", { state: t(`graph.state.${c.state}`), n: c.n })}</option>)}
          </select>
        </label>
      </div>
      <table className="cards" aria-label={t("graph.sourceTable")}>
        <thead>
          <tr>
            <th scope="col">{t("graph.colField")}</th>
            <th scope="col">{t("graph.colState")}</th>
            <th scope="col">{t("graph.colTargets")}</th>
            <th scope="col">{t("graph.colObligations")}</th>
          </tr>
        </thead>
        <tbody>
          {src.rows.map((r) => (
            <tr key={r.label}>
              <th scope="row"><code>{r.label}</code><FieldType row={r} /></th>
              <td data-col={t("graph.colState")} data-state={r.state}><StateLabel state={r.state} /><Why row={r} /></td>
              <td data-col={t("graph.colTargets")}><Targets row={r} /></td>
              <td data-col={t("graph.colObligations")}><Obligations list={r.obligations} jobId={jobId} /></td>
            </tr>
          ))}
        </tbody>
      </table>
      <Pager {...src} label={t("graph.source")} />

      <h2>{t("graph.targetTable")}</h2>
      <table className="cards" aria-label={t("graph.targetTable")}>
        <thead><tr><th scope="col">{t("graph.colField")}</th><th scope="col">{t("graph.colSources")}</th></tr></thead>
        <tbody>
          {tgt.rows.map((r) => (
            <tr key={r.label}>
              <th scope="row"><code>{r.label}</code><FieldType row={r} /></th>
              <td data-col={t("graph.colSources")}><Sources row={r} /></td>
            </tr>
          ))}
        </tbody>
      </table>
      <Pager {...tgt} label={t("graph.target")} />

      {g.whole.length > 0 && (
        <>
          <h2>{t("graph.whole")}</h2>
          <Obligations list={g.whole} jobId={jobId} />
        </>
      )}
    </>
  );
}
