"use client";
import { customBounds, PROFILE_FIELDS } from "@/lib/obligations";
import { useI18n } from "@/lib/i18n";

type Json = Record<string, any>;

/** The proof domain limits a result holds within (the verification profile). */
export function ProfilePanel({ profile, def }: { profile?: Json; def?: Json }) {
  const { t } = useI18n();
  if (!profile) return null;
  const custom = customBounds(profile, def);
  const narrowed = def && typeof profile.maxVectorItems === "number" && profile.maxVectorItems < def.maxVectorItems;
  return (
    <section aria-labelledby="limits" className="panel">
      <h3 id="limits">{t("job.limits")}</h3>
      <p className="muted">{t("job.limitsHelp")}</p>
      <table className="kv">
        <tbody>
          {PROFILE_FIELDS.map((f) => (
            <tr key={f}>
              <th scope="row">{t(`profile.${f}`)}</th>
              <td className="mono">{profile[f] ?? "—"}</td>
              <td>{custom.includes(f) ? <span className="chip chip-warn">{t("job.userSelected")}</span> : <span className="muted">{t("job.serverDefault")}</span>}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {custom.length > 0 && <p className="scope" role="note">{t("job.notUniversal")}</p>}
      {narrowed && <p className="scope" role="note">{t("gate.vectorBound", { used: String(profile.maxVectorItems), default: String(def!.maxVectorItems) })}</p>}
    </section>
  );
}

