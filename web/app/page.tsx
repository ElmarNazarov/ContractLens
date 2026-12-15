"use client";
import Link from "next/link";
import { useState } from "react";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { keys, useAction, useProjects } from "@/lib/queries";
import { ErrorBox, Loading } from "./ui";

export default function Projects() {
  const { t } = useI18n();
  const projects = useProjects();
  const [name, setName] = useState("");
  const create = useAction((n: string) => api("POST", "/v1/projects", { name: n }), () => [keys.projects]);
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    create.mutate(name, { onSuccess: () => setName("") });
  };
  const items = projects.data;
  return (
    <>
      <h1>{t("projects.title")}</h1>
      <ErrorBox error={projects.error ?? create.error} />
      {!items ? (!projects.error && <Loading />) : items.length === 0 ? <p className="muted">{t("projects.empty")}</p> : (
        <ul className="list">
          {items.map((p: { id: string; name: string }) => (
            <li key={p.id}><Link href={`/projects/${p.id}`}>{p.name}</Link><span className="muted mono">{p.id}</span></li>
          ))}
        </ul>
      )}
      <form className="row" onSubmit={submit} style={{ marginTop: 24 }}>
        <label>{t("projects.new")}<input value={name} onChange={(e) => setName(e.target.value)} required maxLength={100} /></label>
        <button type="submit" disabled={create.isPending}>{t("projects.create")}</button>
      </form>
    </>
  );
}
