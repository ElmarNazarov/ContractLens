"use client";
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import messages from "./messages.json";

export type Lang = "en" | "ru";
type Vars = Record<string, string | number>;
export type T = (k: string, vars?: Vars) => string;

/** Look a key up in `lang` (falling back to English) and fill `{name}` placeholders. */
export function translate(lang: Lang, k: string, vars?: Vars): string {
  const s = (messages[lang] as Record<string, string>)[k] ?? (messages.en as Record<string, string>)[k] ?? k;
  return vars ? s.replace(/\{(\w+)\}/g, (m, name: string) => (name in vars ? String(vars[name]) : m)) : s;
}

/** Whether a key exists in the catalogue (for codes the server may add later). */
export const hasKey = (k: string): boolean => k in messages.en;

const Ctx = createContext<{ lang: Lang; setLang: (l: Lang) => void; t: T }>({ lang: "en", setLang: () => {}, t: (k, v) => translate("en", k, v) });

export function I18nProvider({ children, initial }: { children: ReactNode; initial?: Lang }) {
  const [lang, setLangState] = useState<Lang>(initial ?? "en");
  useEffect(() => {
    if (initial) return;
    const saved = localStorage.getItem("cl.lang");
    const l: Lang = saved === "ru" || saved === "en" ? saved : navigator.language.startsWith("ru") ? "ru" : "en";
    setLangState(l);
  }, [initial]);
  useEffect(() => { document.documentElement.lang = lang; }, [lang]);
  const setLang = useCallback((l: Lang) => { localStorage.setItem("cl.lang", l); setLangState(l); }, []);
  const t = useCallback<T>((k, vars) => translate(lang, k, vars), [lang]);
  const value = useMemo(() => ({ lang, setLang, t }), [lang, setLang, t]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export const useI18n = () => useContext(Ctx);
