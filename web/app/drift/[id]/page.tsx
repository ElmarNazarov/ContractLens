"use client";
import Link from "next/link";
import { useParams } from "next/navigation";
import { Affected, Changes } from "@/app/components/DriftResult";
import { ErrorBox, Loading } from "@/app/ui";
import "@/app/flow.css";
import { useI18n } from "@/lib/i18n";
import { useDriftCheck, useProjectRevisions } from "@/lib/queries.flow";

type Json = Record<string, any>;

function Result({ check }: { check: Json }) {
  const { t } = useI18n();
  const revs = useProjectRevisions(check.projectId);
  const schema = revs.schemas.find((s) => s.revisions.some((r) => r.id === check.fromRevisionId));
  const n = (rid: string) => String(schema?.revisions.find((r) => r.id === rid)?.revision ?? rid);
  return (
    <>
      <p><Link href={`/projects/${check.projectId}/drift`}>{t("drift.back")}</Link></p>
      <h1>{t("drift.resultTitle")} <span className="mono muted h1-id">{check.id}</span></h1>
      <p>{schema ? t("drift.pair", { schema: schema.name, from: n(check.fromRevisionId), to: n(check.toRevisionId) }) : <code>{check.fromRevisionId} → {check.toRevisionId}</code>}</p>
      <ErrorBox error={revs.error} />
      <section aria-labelledby="changes-h">
        <h2 id="changes-h">{t("drift.changes")}</h2>
        <Changes changes={check.diff?.changes ?? []} />
      </section>
      <section aria-labelledby="affected-h">
        <h2 id="affected-h">{t("drift.affected")}</h2>
        <Affected check={check} from={n(check.fromRevisionId)} />
      </section>
    </>
  );
}

export default function DriftCheck() {
  const { id } = useParams<{ id: string }>();
  const check = useDriftCheck(id);
  if (!check.data) return <><ErrorBox error={check.error} />{!check.error && <Loading />}</>;
  return <Result check={check.data} />;
}
