"use client";
import Link from "next/link";
import { useEffect, useState } from "react";
import { api } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { ErrorBox } from "./ui";

export default function Projects() {
  const { t } = useI18n();
  const [items, setItems] = useState<any[] | null>(null);
  const [name, setName] = useState("");
  const [error, setError] = useState<unknown>(null);
  const load = () => api("GET", "/v1/projects?limit=200").then((r) => setItems(r.items), setError);
  useEffect(() => { load(); }, []);
  const create = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    try { await api("POST", "/v1/projects", { name }); setName(""); load(); } catch (err) { setError(err); }
  };
  return (
    <>
      <h1>{t("projects.title")}</h1>
      <ErrorBox error={error} />
      {items === null ? <p className="muted">{t("common.loading")}</p> : items.length === 0 ? <p className="muted">{t("projects.empty")}</p> : (
        <ul className="list">
          {items.map((p) => (
            <li key={p.id}><Link href={`/projects/${p.id}`}>{p.name}</Link><span className="muted mono">{p.id}</span></li>
          ))}
        </ul>
      )}
      <form className="row" onSubmit={create} style={{ marginTop: 24 }}>
        <label>{t("projects.new")}<input value={name} onChange={(e) => setName(e.target.value)} required maxLength={100} /></label>
        <button type="submit">{t("projects.create")}</button>
      </form>
    </>
  );
}
