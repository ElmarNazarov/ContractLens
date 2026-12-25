"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useState } from "react";
import type { ApiError } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { usePolicyContext } from "@/lib/queries.gov";
import { ErrorBox, Loading } from "../../../ui";
import { Members, ServicePrincipals } from "../../../components/gov/Members";
import { PolicyForm, PolicyHistory } from "../../../components/gov/Policy";
import { Quota } from "../../../components/gov/Quota";
import { ProjectNav, When } from "../../../components/gov/shared";

export default function ProjectSettings() {
  const { id } = useParams<{ id: string }>();
  const { t } = useI18n();
  const { caller, project, policy, error } = usePolicyContext(id);
  const [conflict, setConflict] = useState<ApiError | null>(null);
  const head = (
    <>
      <p><Link href="/">{t("nav.projects")}</Link></p>
      <h1>{project?.name ?? t("policy.settingsTitle")}</h1>
      <ProjectNav projectId={id} />
      <ErrorBox error={error} />
    </>
  );
  if (!project || !policy) return <>{head}{!error && <Loading />}</>;
  return (
    <>
      {head}
      <p className="small">{t(caller.roles.length === 1 ? "members.yourRole" : "members.yourRoleUnknown", { role: caller.roles.join(", ") })}</p>
      <section aria-labelledby="policy-h">
        <h2 id="policy-h" className="first">{t("policy.title")}</h2>
        <p className="muted small">{t("policy.versionN", { n: policy.version })} · <code>{String(policy.hash).slice(0, 23)}…</code>{policy.updatedBy && <> · <code>{policy.updatedBy}</code> · <When ms={policy.updatedAt} /></>}</p>
        {conflict && <><ErrorBox error={conflict} /><p className="scope" role="note">{t("policy.reloaded")}</p></>}
        <PolicyForm key={policy.version} policy={policy} project={project} caller={caller} onConflict={setConflict} />
        <PolicyHistory projectId={id} />
      </section>
      <section className="section" aria-labelledby="members-h"><h2 id="members-h">{t("members.title")}</h2><Members project={project} caller={caller} /></section>
      <section className="section" aria-labelledby="service-h"><h2 id="service-h">{t("members.serviceTitle")}</h2><ServicePrincipals projectId={id} caller={caller} /></section>
      <section className="section" aria-labelledby="quota-h"><h2 id="quota-h">{t("quota.title")}</h2><Quota projectId={id} /></section>
    </>
  );
}
