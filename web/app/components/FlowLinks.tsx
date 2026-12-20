"use client";
// Links from a project to its analysis screens.
import Link from "next/link";
import { useI18n } from "@/lib/i18n";
import "../flow.css";

export function FlowLinks({ projectId }: { projectId: string }) {
  const { t } = useI18n();
  return (
    <ul className="flow-links">
      <li><Link href={`/projects/${projectId}/drift`}>{t("drift.link")}</Link></li>
      <li><Link href={`/projects/${projectId}/compositions`}>{t("compose.link")}</Link></li>
    </ul>
  );
}
