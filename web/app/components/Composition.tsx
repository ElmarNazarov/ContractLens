"use client";
// Multi-hop composition (CL-FR-25, spec §3 S7): the ordered chain of mapping versions, and
// after a run the hop that loses information, from counterexamples the interpreter replayed.
import Link from "next/link";
import { useEffect, useRef, useState } from "react";
import { handoffGaps, MAX_HOPS, MIN_HOPS, type Loss } from "@/lib/composition";
import { useI18n } from "@/lib/i18n";
import { ErrorBox } from "../ui";

type Json = Record<string, any>;

export function CompositionForm({ mappings, busy, error, onCreate }: {
  mappings: Array<{ id: string; name: string; versions: Json[] }>;
  busy: boolean;
  error: unknown;
  onCreate: (b: { name: string; stages: string[] }) => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState("");
  const [hops, setHops] = useState(() => [{ key: 0, id: "" }, { key: 1, id: "" }]);
  const next = useRef(2);
  // A moved or added row takes the focus on its selector, a removed one gives it to "add".
  const [focus, setFocus] = useState<string | null>(null);
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (focus === null) return;
    form.current?.querySelector<HTMLElement>(`[data-focus="${focus}"]`)?.focus();
    setFocus(null);
  }, [focus]);
  const docs = new Map<string, Json>(mappings.flatMap((m) => m.versions.map((v): [string, Json] => [v.id, v])));
  const gaps = handoffGaps(hops.map((h) => docs.get(h.id)));
  const ready = name.trim() !== "" && hops.every((h) => h.id);
  const full = hops.length >= MAX_HOPS;

  const move = (i: number, d: -1 | 1) => {
    const a = hops.slice();
    [a[i], a[i + d]] = [a[i + d], a[i]];
    setHops(a);
    setFocus(String(a[i + d].key));
  };
  const remove = (key: number) => {
    setHops(hops.filter((x) => x.key !== key));
    setFocus("add");
  };
  const add = () => {
    if (full) return;
    const key = next.current++;
    setHops([...hops, { key, id: "" }]);
    setFocus(String(key));
  };
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (ready) onCreate({ name: name.trim(), stages: hops.map((h) => h.id) });
  };
  return (
    <form ref={form} className="grid-form" onSubmit={submit}>
      <div className="row"><label>{t("compose.name")}<input value={name} onChange={(e) => setName(e.target.value)} required maxLength={100} /></label></div>
      <fieldset>
        <legend>{t("compose.hops")}</legend>
        <p className="muted small">{t("compose.limits", { min: MIN_HOPS, max: MAX_HOPS })}</p>
        <ol className="hop-form">
          {hops.map((h, i) => {
            const n = i + 1;
            return (
              <li key={h.key}>
                <div className="row">
                  <label>{t("compose.hop", { n })}
                    <select data-focus={h.key} required value={h.id} onChange={(e) => setHops(hops.map((x) => (x.key === h.key ? { ...x, id: e.target.value } : x)))}>
                      <option value="">{t("compose.choose")}</option>
                      {mappings.filter((m) => m.versions.length > 0).map((m) => (
                        <optgroup key={m.id} label={m.name}>
                          {m.versions.slice().reverse().map((v) => (
                            <option key={v.id} value={v.id} disabled={!!v.revokedAt}>
                              {v.revokedAt ? t("compose.optionRevoked", { mapping: m.name, n: v.revision }) : t("compose.option", { mapping: m.name, n: v.revision })}
                            </option>
                          ))}
                        </optgroup>
                      ))}
                    </select>
                  </label>
                  <button type="button" className="quiet small" aria-label={t("compose.up", { n })} disabled={i === 0} onClick={() => move(i, -1)}>↑</button>
                  <button type="button" className="quiet small" aria-label={t("compose.down", { n })} disabled={i === hops.length - 1} onClick={() => move(i, 1)}>↓</button>
                  <button type="button" className="quiet small" aria-label={t("compose.remove", { n })} disabled={hops.length <= MIN_HOPS} onClick={() => remove(h.key)}>×</button>
                </div>
                {gaps.includes(n) && <p className="marker" role="note">{t("compose.gap", { n, prev: i })}</p>}
              </li>
            );
          })}
        </ol>
        <p><button type="button" className="quiet" data-focus="add" aria-disabled={full} onClick={add}>{t("compose.add")}</button></p>
      </fieldset>
      <ErrorBox error={error} />
      <div><button type="submit" disabled={busy || !ready}>{t("compose.run")}</button></div>
    </form>
  );
}

type Versions = Array<Json | undefined>;

/** The hops in order; a hop that loses information or fails says so. */
export function Chain({ stages, versions, losses }: { stages: string[]; versions: Versions; losses: Loss[] }) {
  const { t } = useI18n();
  return (
    <ol className="chain" aria-label={t("compose.chain")}>
      {stages.map((id, i) => {
        const v = versions[i];
        const here = losses.filter((l) => l.hop === i + 1);
        const paths = [...new Set(here.filter((l) => l.path !== null).map((l) => l.path))];
        return (
          <li key={i} className={here.length ? "hop-loss" : undefined}>
            <div className="muted small">{t("compose.hopOf", { n: i + 1, total: stages.length })}</div>
            <h3>
              {v ? <Link href={`/mappings/${v.mappingId}`}>{t("compose.option", { mapping: v.mappingName, n: v.revision })}</Link> : <code>{id}</code>}
              {v?.revokedAt && <> <span className="badge t-COUNTEREXAMPLE">{t("compose.revoked")}</span></>}
            </h3>
            {paths.length > 0 && <p className="badge t-COUNTEREXAMPLE">{t("compose.losesHere", { paths: paths.join(", ") })}</p>}
            {here.some((l) => l.path === null) && <p className="badge t-COUNTEREXAMPLE">{t("compose.failsHere")}</p>}
            {v && <p className="small"><Link href={`/versions/${id}/graph`}>{t("graph.link")}<span className="sr-only"> {v.mappingName}</span></Link></p>}
          </li>
        );
      })}
    </ol>
  );
}

/** One card per replayed counterexample: what is lost, at which hop, and the witness. */
export function LossList({ losses, stages, versions, jobId }: { losses: Loss[]; stages: string[]; versions: Versions; jobId: string }) {
  const { t } = useI18n();
  const title = (l: Loss): string => {
    if (l.hop === null) return l.path !== null ? t("compose.lossUnknownHop", { path: l.path }) : t("compose.failUnknownHop", { id: l.obligation });
    const at = { hop: l.hop, total: stages.length, mapping: versions[l.hop - 1]?.mappingName ?? stages[l.hop - 1] };
    return l.path !== null ? t("compose.lossAt", { ...at, path: l.path }) : t("compose.failAt", at);
  };
  return (
    <>
      {losses.map((l) => (
        <div key={l.obligation} className="loss-card">
          <h3>{title(l)}</h3>
          {l.path !== null && <p>{t("compose.declaredAt", { n: l.declaredAt })}</p>}
          <p className="muted small">{l.explanation}</p>
          {l.sampled && <p className="small">{t("compose.sampled")}</p>}
          <p><Link href={`/jobs/${jobId}/witness/${encodeURIComponent(l.obligation)}`}>{t("compose.openWitness", { id: l.obligation })}</Link></p>
        </div>
      ))}
    </>
  );
}
