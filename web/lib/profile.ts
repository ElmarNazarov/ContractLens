// Bounded proof profile chosen in the verify form (CL-NFR-03). The server refuses bounds
// above /capabilities.profileCeiling; a vector bound below the default narrows the proved
// domain, so such a result cannot gate compilation or bundle export (server proof_gate).
import { PROFILE_FIELDS } from "./obligations";

export type Profile = Record<(typeof PROFILE_FIELDS)[number], number>;
/** Server bound of verification samples (create_verification_job). */
export const MAX_VERIFY_SAMPLES = 20_000;

export interface ProfileCheck {
  errors: Array<{ field: string; key: string; vars: Record<string, string> }>;
  /** maxVectorItems below the default: the proof holds only for shorter lists. */
  narrowsDomain: boolean;
  /** Fields that differ from the default (user-selected, not universal). */
  custom: string[];
}

export function checkProfile(p: Record<string, number>, ceiling: Record<string, number>, def: Record<string, number>, samples?: number): ProfileCheck {
  const errors: ProfileCheck["errors"] = [];
  for (const f of PROFILE_FIELDS) {
    const v = p[f];
    if (!Number.isInteger(v) || v < 1) errors.push({ field: f, key: "verify.errPositive", vars: { field: f } });
    else if (ceiling[f] !== undefined && v > ceiling[f]) errors.push({ field: f, key: "verify.errCeiling", vars: { field: f, max: String(ceiling[f]) } });
  }
  if (samples !== undefined && (!Number.isInteger(samples) || samples < 0 || samples > MAX_VERIFY_SAMPLES)) {
    errors.push({ field: "samples", key: "verify.errSamples", vars: { max: String(MAX_VERIFY_SAMPLES) } });
  }
  return {
    errors,
    narrowsDomain: Number.isInteger(p.maxVectorItems) && def.maxVectorItems !== undefined && p.maxVectorItems < def.maxVectorItems,
    custom: PROFILE_FIELDS.filter((f) => p[f] !== def[f]),
  };
}
