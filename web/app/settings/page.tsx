"use client";
import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useI18n } from "@/lib/i18n";

export default function Settings() {
  const { t } = useI18n();
  const [tok, setTok] = useState("");
  const [saved, setSaved] = useState(false);
  const cache = useQueryClient();
  // What was read with one token is not shown under another, or without one.
  const change = (next: string | null) => {
    if (next === null) sessionStorage.removeItem("cl.token");
    else sessionStorage.setItem("cl.token", next);
    cache.clear();
    setSaved(next !== null);
  };
  return (
    <>
      <h1>{t("settings.title")}</h1>
      <p className="muted">{t("settings.help")}</p>
      <form className="row" onSubmit={(e) => { e.preventDefault(); change(tok); setTok(""); }}>
        <label>{t("settings.token")}<input type="password" autoComplete="off" value={tok} onChange={(e) => setTok(e.target.value)} required /></label>
        <button type="submit">{t("settings.save")}</button>
        <button type="button" className="quiet" onClick={() => change(null)}>{t("settings.clear")}</button>
      </form>
      {saved && <p className="ok" role="status">{t("settings.saved")}</p>}
    </>
  );
}
