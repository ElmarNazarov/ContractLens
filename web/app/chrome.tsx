"use client";
import Link from "next/link";
import type { ReactNode } from "react";
import { I18nProvider, useI18n } from "@/lib/i18n";

function Side() {
  const { t, lang, setLang } = useI18n();
  return (
    <nav className="side" aria-label="Main">
      <Link href="/" className="brand">ContractLens</Link>
      <p className="tagline">{t("app.tagline")}</p>
      <Link href="/" className="nav">{t("nav.projects")}</Link>
      <Link href="/settings" className="nav">{t("nav.settings")}</Link>
      <button className="quiet lang" onClick={() => setLang(lang === "en" ? "ru" : "en")} lang={lang === "en" ? "ru" : "en"}>
        {t("nav.language")}
      </button>
    </nav>
  );
}

export function Chrome({ children }: { children: ReactNode }) {
  return (
    <I18nProvider>
      <div className="shell">
        <Side />
        <main id="main">{children}</main>
      </div>
    </I18nProvider>
  );
}
