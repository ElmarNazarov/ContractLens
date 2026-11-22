"use client";
import { useState } from "react";
import { useI18n } from "@/lib/i18n";

export default function Settings() {
  const { t } = useI18n();
  const [tok, setTok] = useState("");
  const [saved, setSaved] = useState(false);
  return (
    <>
      <h1>{t("settings.title")}</h1>
      <p className="muted">{t("settings.help")}</p>
      <form className="row" onSubmit={(e) => { e.preventDefault(); sessionStorage.setItem("cl.token", tok); setTok(""); setSaved(true); }}>
        <label>{t("settings.token")}<input type="password" autoComplete="off" value={tok} onChange={(e) => setTok(e.target.value)} required /></label>
        <button type="submit">{t("settings.save")}</button>
        <button type="button" className="quiet" onClick={() => { sessionStorage.removeItem("cl.token"); setSaved(false); }}>{t("settings.clear")}</button>
      </form>
      {saved && <p className="ok" role="status">{t("settings.saved")}</p>}
    </>
  );
}
