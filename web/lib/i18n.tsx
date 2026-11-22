"use client";
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import messages from "./messages.json";

export type Lang = "en" | "ru";
type Key = keyof typeof messages.en;
const Ctx = createContext<{ lang: Lang; setLang: (l: Lang) => void; t: (k: Key | string) => string }>({ lang: "en", setLang: () => {}, t: (k) => k });

export function I18nProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>("en");
  useEffect(() => {
    const saved = localStorage.getItem("cl.lang");
    const l: Lang = saved === "ru" || saved === "en" ? saved : navigator.language.startsWith("ru") ? "ru" : "en";
    setLangState(l);
  }, []);
  useEffect(() => { document.documentElement.lang = lang; }, [lang]);
  const setLang = (l: Lang) => { localStorage.setItem("cl.lang", l); setLangState(l); };
  const t = (k: string) => (messages[lang] as Record<string, string>)[k] ?? (messages.en as Record<string, string>)[k] ?? k;
  return <Ctx.Provider value={{ lang, setLang, t }}>{children}</Ctx.Provider>;
}

export const useI18n = () => useContext(Ctx);
