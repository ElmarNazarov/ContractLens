"use client";
import { ApiError } from "@/lib/api";
import { useI18n } from "@/lib/i18n";

export function ErrorBox({ error }: { error: unknown }) {
  const { t } = useI18n();
  if (!error) return null;
  const e = error instanceof ApiError ? error : null;
  return (
    <div className="error" role="alert">
      <strong>{e ? t(`error.${e.code}`) : t("error.prefix")}</strong> <span className="muted">{e ? `${e.detail} (${e.code})` : String(error)}</span>
      {e && e.errors.length > 0 && (
        <ul>
          {e.errors.map((d, i) => (
            <li key={i}><code>{d.path || "/"}</code>{d.span ? ` line ${d.span.line}` : ""}: {d.message}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function Status({ s }: { s: string }) {
  const { t } = useI18n();
  return <span className={`badge t-${s}`}>{t(`status.${s}`)}</span>;
}
