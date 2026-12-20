"use client";
// Client-side paging of long result lists: previous/next buttons and the position as text.
import { useState } from "react";
import { useI18n } from "@/lib/i18n";

/** The current page of `items`; a shorter list never leaves the view on an empty page. */
export function usePage<T>(items: T[], size: number) {
  const [wanted, setPage] = useState(0);
  const pages = Math.max(1, Math.ceil(items.length / size));
  const page = Math.min(wanted, pages - 1);
  return { rows: items.slice(page * size, (page + 1) * size), page, pages, setPage, total: items.length };
}

export function Pager({ page, pages, total, setPage, label }: { page: number; pages: number; total: number; setPage: (n: number) => void; label: string }) {
  const { t } = useI18n();
  if (pages <= 1) return null;
  // aria-disabled keeps the focus on a button that has just reached the end of the list.
  const step = (n: number, off: boolean, text: string) => (
    <button type="button" className="quiet small" aria-disabled={off} onClick={() => { if (!off) setPage(n); }}>{text}</button>
  );
  return (
    <div className="row pager" role="group" aria-label={t("drift.pageOf", { label })}>
      {step(page - 1, page === 0, t("drift.pagePrev"))}
      <span role="status" className="small">{t("drift.page", { page: page + 1, pages, n: total })}</span>
      {step(page + 1, page === pages - 1, t("drift.pageNext"))}
    </div>
  );
}
