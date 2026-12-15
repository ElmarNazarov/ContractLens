"use client";
import Link from "next/link";
import { useState, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { I18nProvider, useI18n } from "@/lib/i18n";
import { makeQueryClient } from "@/lib/queries";

function Side() {
  const { t, lang, setLang } = useI18n();
  return (
    <nav className="side" aria-label={t("nav.label")}>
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

function SkipLink() {
  const { t } = useI18n();
  return <a className="skip" href="#main">{t("nav.skip")}</a>;
}

export function Chrome({ children }: { children: ReactNode }) {
  const [client] = useState(makeQueryClient);
  return (
    <QueryClientProvider client={client}>
      <I18nProvider>
        <SkipLink />
        <div className="shell">
          <Side />
          <main id="main" tabIndex={-1}>{children}</main>
        </div>
      </I18nProvider>
    </QueryClientProvider>
  );
}
