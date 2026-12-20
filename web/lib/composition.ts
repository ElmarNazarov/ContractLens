// Multi-hop composition model (CL-FR-25, spec §3 S7): stages before a run, and the hop that
// loses information after it. Hops are counted from 1, as in the verifier's explanations;
// obligation ids count stages from 0 (`collision@stage1:channel` belongs to hop 2).
import { stageOf } from "./obligations";
import { runtimeError, shownWitnesses } from "./witness";

type Json = Record<string, any>;

export const MIN_HOPS = 2;
export const MAX_HOPS = 8;

/** Positions (1-based) of hops whose source revision is not the target revision of the hop before. */
export function handoffGaps(hops: Array<Json | undefined>): number[] {
  const out: number[] = [];
  for (let i = 1; i < hops.length; i++) {
    const [a, b] = [hops[i - 1]?.targetSchemaRevisionId, hops[i]?.sourceSchemaRevisionId];
    if (a && b && a !== b) out.push(i + 1);
  }
  return out;
}

export interface Loss {
  obligation: string;
  /** Preserved path that is lost, or null when a legal input fails on the way. */
  path: string | null;
  /** Hop whose contract the path belongs to (1-based). */
  declaredAt: number;
  /** Hop after which the two inputs are the same, or where the input fails; null if not reported. */
  hop: number | null;
  /** Found by sampling instead of the solver. Both were replayed by the interpreter. */
  sampled: boolean;
  explanation: string;
}

/** Where information is lost: one entry per obligation with a replayed counterexample. */
export function losses(results: Json[], hops: number): Loss[] {
  const out: Loss[] = [];
  for (const r of results) {
    const w = shownWitnesses(r)[0];
    if (!w) continue;
    const id = String(r.id ?? "");
    const m = /^collision(?:@stage\d+)?:(.+)$/.exec(id);
    let hop: number | null = null;
    if (m) {
      const at = [...w.explanation.matchAll(/; first lost at hop (\d+) of (\d+)/g)].at(-1);
      if (at && Number(at[2]) === hops) hop = Number(at[1]);
    } else {
      const at = /^stage(\d+):/.exec(runtimeError(w.observed)?.at ?? "");
      if (at) hop = Number(at[1]) + 1;
    }
    if (hop !== null && (hop < 1 || hop > hops)) hop = null;
    out.push({ obligation: id, path: m ? m[1] : null, declaredAt: (stageOf(id) ?? 0) + 1, hop, sampled: w.source === "empirical", explanation: w.explanation });
  }
  return out;
}

/** Every preserved path is PROVED end to end, within no narrowed scope. */
export function nothingLost(results: Json[]): boolean {
  const kept = results.filter((r) => r.kind === "collision");
  return kept.length > 0 && kept.every((r) => r.status === "PROVED" && !(r.narrowed?.length > 0));
}
