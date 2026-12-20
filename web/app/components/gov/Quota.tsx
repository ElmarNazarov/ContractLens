"use client";
// Limits in force and usage of a project; only an instance operator may change them
// (§17.3 budgets; crates/server/src/quota.rs).
import { useState } from "react";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { ExactNumber, numberText } from "@/lib/json";
import { govKeys, useGovAction, useOperator, useQuota } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../ui";

type Json = Record<string, any>;
export const LIMITS = ["maxQueuedJobs", "maxRunningJobs", "maxStorageBytes", "maxModelCallsPerDay"] as const;

function Usage({ label, used, limit, zeroUnlimited }: { label: string; used: unknown; limit: unknown; zeroUnlimited?: boolean }) {
  const { t, lang } = useI18n();
  const fmt = (v: unknown) => { const s = numberText(v) ?? "0"; return /^\d+$/.test(s) ? new Intl.NumberFormat(lang).format(BigInt(s)) : s; };
  const max = Number(numberText(limit) ?? 0);
  const unlimited = zeroUnlimited && max === 0;
  return (
    <div style={{ margin: "10px 0" }}>
      <div>{label}: <strong>{fmt(used)}</strong> {unlimited ? t("quota.unlimited") : t("quota.of", { max: fmt(limit) })}</div>
      {!unlimited && max > 0 && <progress className="meter" aria-label={label} max={max} value={Math.min(max, Number(numberText(used) ?? 0))} />}
    </div>
  );
}

function OperatorForm({ projectId, quota }: { projectId: string; quota: Json }) {
  const { t } = useI18n();
  const [v, setV] = useState<Record<string, string>>(() => Object.fromEntries(LIMITS.map((k) => [k, numberText(quota.overrides?.[k]) ?? ""])));
  const bad = LIMITS.filter((k) => v[k] && !/^(?:0|[1-9]\d{0,18})$/.test(v[k]));
  const save = useGovAction(() => api("PUT", `/v1/projects/${projectId}/quota`, Object.fromEntries(LIMITS.map((k) => [k, v[k] ? new ExactNumber(v[k]) : null]))), () => [govKeys.quota(projectId)]);
  return (
    <form onSubmit={(e) => { e.preventDefault(); save.mutate(undefined); }}>
      <h3>{t("quota.operatorTitle")}</h3>
      <p className="why">{t("quota.operatorHelp")}</p>
      <div className="row">{LIMITS.map((k) => <label key={k}>{t(`quota.${k}`)}<input inputMode="numeric" value={v[k]} placeholder={numberText(quota.limits?.[k]) ?? ""} aria-invalid={bad.includes(k)} onChange={(e) => setV({ ...v, [k]: e.target.value.trim() })} /></label>)}
        <button type="submit" disabled={bad.length > 0 || save.isPending}>{t("quota.save")}</button></div>
      {bad.length > 0 && <p className="field-error" role="alert">{t("quota.bad")}</p>}
      <ErrorBox error={save.error} />
      {save.isSuccess && <p role="status">{t("quota.saved")}</p>}
    </form>
  );
}

export function Quota({ projectId }: { projectId: string }) {
  const { t } = useI18n();
  const quota = useQuota(projectId);
  const operator = useOperator();
  const q = quota.data;
  if (!q) return <><ErrorBox error={quota.error} />{!quota.error && <Loading />}</>;
  return (
    <>
      <Usage label={t("quota.storage")} used={q.usage.storageBytes} limit={q.limits.maxStorageBytes} zeroUnlimited />
      <Usage label={t("quota.modelCalls")} used={q.usage.modelCallsToday} limit={q.limits.maxModelCallsPerDay} />
      <dl className="facts"><dt>{t("quota.maxQueuedJobs")}</dt><dd>{numberText(q.limits.maxQueuedJobs)}</dd><dt>{t("quota.maxRunningJobs")}</dt><dd>{numberText(q.limits.maxRunningJobs)}</dd></dl>
      <p className="muted small">{t("quota.help")}</p>
      {operator.data === true ? <OperatorForm projectId={projectId} quota={q} /> : operator.data === false && <p className="marker marker-info" role="note">{t("quota.operatorOnly")}</p>}
      <ErrorBox error={operator.error} />
    </>
  );
}
