"use client";
// Members and roles, and service principals whose token is shown once (CL-FR-01, §17.3).
import { useState } from "react";
import { can, isOwner, membersOf, ROLES, SERVICE_PREFIX, type Caller } from "@/lib/access";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { keys } from "@/lib/queries";
import { govKeys, useGovAction, useServicePrincipals } from "@/lib/queries.gov";
import { CopyButton, ErrorBox, Loading } from "../../ui";
import { ConfirmButton, StateBadge, When } from "./shared";

type Json = Record<string, any>;
const isManager = (r: string) => r === "Owner" || r === "Admin";

export function Members({ project, caller }: { project: Json; caller: Caller }) {
  const { t } = useI18n();
  const [principal, setPrincipal] = useState("");
  const [role, setRole] = useState("Developer");
  const change = useGovAction((m: { principal: string; role: string | null }) => api("POST", `/v1/projects/${project.id}/members`, m), () => [keys.project(project.id), govKeys.servicePrincipals(project.id)]);
  const manage = can(caller, "manage") !== "no";
  const owner = isOwner(caller) !== "no";
  const people = membersOf(project).filter((m) => !m.id.startsWith(SERVICE_PREFIX));
  const owners = people.filter((m) => m.role === "Owner").length;
  const assignable = ROLES.filter((r) => owner || !isManager(r));
  return (
    <>
      <p className="muted small">{t("members.help")}</p>
      {!manage ? <p className="marker" role="note">{t("members.needManager")}</p> : !owner && <p className="why">{t("members.ownerOnly")}</p>}
      <table className="stack">
        <thead><tr><th scope="col">{t("members.principal")}</th><th scope="col">{t("members.role")}</th><th scope="col">{t("members.may")}</th>{manage && <th scope="col">{t("members.actions")}</th>}</tr></thead>
        <tbody>
          {people.map((m) => {
            const lastOwner = m.role === "Owner" && owners === 1;
            const locked = !manage || (isManager(m.role) && !owner) || lastOwner;
            const self = m.id === caller.id;
            return (
              <tr key={m.id}>
                <th scope="row"><code>{m.id}</code>{self && <span className="muted"> ({t("members.you")})</span>}</th>
                <td>{locked ? m.role : (
                  <select aria-label={t("members.roleOf", { who: m.id })} value={m.role} disabled={change.isPending} onChange={(e) => change.mutate({ principal: m.id, role: e.target.value })}>
                    {assignable.map((r) => <option key={r} value={r}>{r}</option>)}
                  </select>
                )}{lastOwner && <p className="why">{t("members.lastOwner")}</p>}</td>
                <td className="small">{t(`members.roleHelp.${m.role}`)}</td>
                {manage && <td>{!locked && !self && <ConfirmButton danger label={<>{t("members.remove")}<span className="sr-only"> {m.id}</span></>} confirm={t("members.remove")} text={t("members.removeText", { who: m.id })} busy={change.isPending} onConfirm={() => change.mutate({ principal: m.id, role: null })} />}</td>}
              </tr>
            );
          })}
        </tbody>
      </table>
      <ErrorBox error={change.error} />
      {manage && (
        <form className="row" style={{ marginTop: 14 }} onSubmit={(e) => { e.preventDefault(); change.mutate({ principal: principal.trim(), role }, { onSuccess: () => setPrincipal("") }); }}>
          <label>{t("members.newPrincipal")}<input value={principal} onChange={(e) => setPrincipal(e.target.value)} required maxLength={200} spellCheck={false} autoComplete="off" /></label>
          <label>{t("members.role")}<select value={role} onChange={(e) => setRole(e.target.value)}>{assignable.map((r) => <option key={r} value={r}>{r}</option>)}</select></label>
          <button type="submit" disabled={change.isPending || !principal.trim() || people.some((m) => m.id === principal.trim())}>{t("members.add")}</button>
        </form>
      )}
    </>
  );
}

const DAYS = [1, 7, 30, 90];
const SERVICE_ROLES = ["Service", "Developer", "Operator"];

function Lifetime({ value, onChange }: { value: number; onChange: (n: number) => void }) {
  const { t } = useI18n();
  return <label>{t("members.tokenLifetime")}<select value={value} onChange={(e) => onChange(Number(e.target.value))}>{DAYS.map((d) => <option key={d} value={d}>{t("members.days", { n: d })}</option>)}</select></label>;
}

export function ServicePrincipals({ projectId, caller }: { projectId: string; caller: Caller }) {
  const { t } = useI18n();
  const list = useServicePrincipals(projectId);
  const [name, setName] = useState("");
  const [role, setRole] = useState("Service");
  const [days, setDays] = useState(30);
  // The token lives in this component only: not in a cache, a URL or browser storage.
  const [secret, setSecret] = useState<{ name: string; token: string } | null>(null);
  const invalidate = () => [govKeys.servicePrincipals(projectId), keys.project(projectId)];
  const show = (r: Json) => { if (typeof r.token === "string") setSecret({ name: r.name, token: r.token }); };
  const create = useGovAction(() => api<Json>("POST", `/v1/projects/${projectId}/service-principals`, { name: name.trim(), role, ttlSeconds: days * 86400 }), invalidate);
  const rotate = useGovAction((id: string) => api<Json>("POST", `/v1/service-principals/${id}/rotate`, { ttlSeconds: days * 86400 }), invalidate);
  const revoke = useGovAction((id: string) => api<Json>("POST", `/v1/service-principals/${id}/revoke`), invalidate);
  if (list.data === null || can(caller, "manage") === "no") return <p className="marker" role="note">{t("members.needManager")}</p>;
  if (!list.data) return <><ErrorBox error={list.error} />{!list.error && <Loading />}</>;
  const now = Date.now();
  const busy = create.isPending || rotate.isPending || revoke.isPending;
  return (
    <>
      <p className="muted small">{t("members.serviceHelp")}</p>
      {secret && (
        <div className="scope" role="alert">
          <strong>{t("members.tokenOnce", { name: secret.name })}</strong>
          <code className="secret">{secret.token}</code>
          <div className="row"><CopyButton text={secret.token} label={t("members.token")} /><button type="button" onClick={() => { setSecret(null); create.reset(); rotate.reset(); }}>{t("members.tokenStored")}</button></div>
        </div>
      )}
      {list.data.length === 0 ? <p className="muted">{t("members.noService")}</p> : (
        <table className="stack">
          <thead><tr><th scope="col">{t("members.serviceName")}</th><th scope="col">{t("members.role")}</th><th scope="col">{t("approvals.stateLabel")}</th><th scope="col">{t("approvals.expires")}</th><th scope="col">{t("members.actions")}</th></tr></thead>
          <tbody>
            {list.data.map((s) => {
              const state = s.revokedAt ? "revoked" : Number(s.expiresAt) <= now ? "expired" : "active";
              return (
                <tr key={s.id}>
                  <th scope="row">{s.name}<div className="small muted"><code>{s.principal}</code></div></th>
                  <td>{s.role}</td><td><StateBadge s={state} /></td><td data-label={t("approvals.expires")}><When ms={s.expiresAt} /></td>
                  <td>{state !== "revoked" && <div className="row-tight">
                    <ConfirmButton label={<>{t("members.rotate")}<span className="sr-only"> {s.name}</span></>} confirm={t("members.rotate")} text={t("members.rotateText", { n: days })} busy={busy} onConfirm={() => rotate.mutateAsync(s.id).then(show, () => {})} />
                    <ConfirmButton danger label={<>{t("approvals.revoke")}<span className="sr-only"> {s.name}</span></>} confirm={t("approvals.revoke")} text={t("members.revokeText")} busy={busy} onConfirm={() => revoke.mutate(s.id)} />
                  </div>}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <ErrorBox error={create.error ?? rotate.error ?? revoke.error} />
      <form className="row" style={{ marginTop: 14 }} onSubmit={(e) => { e.preventDefault(); create.mutateAsync(undefined).then((r) => { show(r); setName(""); }, () => {}); }}>
        <label>{t("members.serviceName")}<input value={name} onChange={(e) => setName(e.target.value)} required maxLength={100} /></label>
        <label>{t("members.role")}<select value={role} onChange={(e) => setRole(e.target.value)}>{SERVICE_ROLES.map((r) => <option key={r} value={r}>{r}</option>)}</select></label>
        <Lifetime value={days} onChange={setDays} />
        <button type="submit" disabled={busy || !name.trim()}>{t("members.createService")}</button>
      </form>
    </>
  );
}
