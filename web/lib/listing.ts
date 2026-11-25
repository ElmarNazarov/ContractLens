// Pure helpers for API listings. Kept free of imports so that node --test can load them.

export interface Page<T> { items: T[]; nextCursor?: string | null }

/** Every item of a cursor-paginated listing. API listings are ordered oldest first. */
export async function allItems<T>(get: (cursor?: string) => Promise<Page<T>>): Promise<T[]> {
  const out: T[] = [];
  let cursor: string | undefined;
  for (;;) {
    const p = await get(cursor);
    out.push(...p.items);
    if (!p.nextCursor) return out;
    cursor = p.nextCursor;
  }
}

/** The newest `n` entries of an oldest-first list, newest first. */
export function latest<T>(items: T[], n: number): T[] {
  return items.slice(-n).reverse();
}

/** Revocation of a mapping version's approval, or null if it is still approved. */
export function revocation(v: { revokedAt?: unknown; revokedBy?: string; revokeReason?: string }): { by?: string; reason?: string } | null {
  return v.revokedAt ? { by: v.revokedBy, reason: v.revokeReason } : null;
}
