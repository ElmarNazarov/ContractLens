"use client";
// Server state of the analysis screens: drift checks, compositions and the field graph.
import { useQueries, useQuery } from "@tanstack/react-query";
import { api } from "./api";
import { allItems } from "./listing";
import { keys, useMappings, useSchemas } from "./queries";

type Json = Record<string, any>;

export const flowKeys = {
  driftChecks: (pid: string) => ["driftChecks", pid] as const,
  driftCheck: (id: string) => ["driftCheck", id] as const,
  compositions: (pid: string) => ["compositions", pid] as const,
  composition: (id: string) => ["composition", id] as const,
};

const all = (path: string) => () => allItems<any>((c) => api("GET", `${path}?limit=200${c ? `&cursor=${encodeURIComponent(c)}` : ""}`));

export const useDriftChecks = (pid: string) => useQuery({ queryKey: flowKeys.driftChecks(pid), queryFn: all(`/v1/projects/${pid}/drift-checks`) });
/** A stored drift check never changes. */
export const useDriftCheck = (id: string) =>
  useQuery({ queryKey: flowKeys.driftCheck(id), queryFn: () => api("GET", `/v1/drift-checks/${id}/results`), staleTime: Infinity });

export const useCompositions = (pid: string) => useQuery({ queryKey: flowKeys.compositions(pid), queryFn: all(`/v1/projects/${pid}/compositions`) });
export const useComposition = (id: string) =>
  useQuery({ queryKey: flowKeys.composition(id), queryFn: () => api("GET", `/v1/compositions/${id}`), staleTime: Infinity });

/** Schemas of a project, each with its revisions (oldest first). */
export function useProjectRevisions(pid: string) {
  const schemas = useSchemas(pid);
  const list: Json[] = schemas.data ?? [];
  const revs = useQueries({ queries: list.map((s) => ({ queryKey: keys.schemaRevisions(s.id), queryFn: all(`/v1/schemas/${s.id}/revisions`) })) });
  return {
    error: schemas.error ?? revs.find((r) => r.error)?.error ?? null,
    ready: !!schemas.data && revs.every((r) => r.data),
    schemas: list.map((s, i) => ({ id: String(s.id), name: String(s.name), revisions: (revs[i]?.data ?? []) as Json[] })),
  };
}

/** Mappings of a project, each with its approved versions (oldest first). */
export function useProjectVersions(pid: string) {
  const mappings = useMappings(pid);
  const list: Json[] = mappings.data ?? [];
  const versions = useQueries({ queries: list.map((m) => ({ queryKey: keys.versions(m.id), queryFn: all(`/v1/mappings/${m.id}/versions`) })) });
  return {
    error: mappings.error ?? versions.find((r) => r.error)?.error ?? null,
    ready: !!mappings.data && versions.every((r) => r.data),
    mappings: list.map((m, i) => ({ id: String(m.id), name: String(m.name), versions: (versions[i]?.data ?? []) as Json[] })),
  };
}

/** Mapping versions by id (an approval can be revoked, so they are read again when old). */
export const useVersionDocs = (ids: string[]) =>
  useQueries({ queries: ids.map((id) => ({ queryKey: ["versionDoc", id], queryFn: () => api<Json>("GET", `/v1/mapping-versions/${id}`) })) });
