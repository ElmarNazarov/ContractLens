"use client";
// Server state through TanStack Query (spec §6): one cache, polling for running jobs that
// stops at a terminal state, and invalidation after every mutation.
import { QueryClient, useMutation, useQueries, useQuery, useQueryClient, type QueryKey } from "@tanstack/react-query";
import { api, ApiError } from "./api";
import { jobRefetchInterval } from "./jobs";
import { allItems } from "./listing";
import type { VerdictContext } from "./verdict";

export const keys = {
  capabilities: ["capabilities"] as const,
  toolchains: ["toolchains"] as const,
  projects: ["projects"] as const,
  project: (id: string) => ["project", id] as const,
  schemas: (pid: string) => ["schemas", pid] as const,
  schemaRevisions: (sid: string) => ["schemaRevisions", sid] as const,
  schemaRevision: (rid: string) => ["schemaRevision", rid] as const,
  mappings: (pid: string) => ["mappings", pid] as const,
  mapping: (id: string) => ["mapping", id] as const,
  mappingRevisions: (id: string) => ["mappingRevisions", id] as const,
  versions: (mid: string) => ["versions", mid] as const,
  versionJobs: (vid: string) => ["versionJobs", vid] as const,
  plan: (vid: string) => ["plan", vid] as const,
  job: (id: string) => ["job", id] as const,
};

export function makeQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        // Client errors (404, 403, 422) do not get better by retrying.
        retry: (n, e) => !(e instanceof ApiError && e.status < 500) && n < 2,
        refetchOnWindowFocus: false,
        staleTime: 2_000,
      },
    },
  });
}

const get = <T = any>(path: string) => () => api<T>("GET", path);
/** Every item of a cursor-paginated listing (oldest first). */
const all = (path: string) => () => allItems<any>((c) => api("GET", `${path}?limit=200${c ? `&cursor=${encodeURIComponent(c)}` : ""}`));

export const useCapabilities = () => useQuery({ queryKey: keys.capabilities, queryFn: get("/v1/capabilities"), staleTime: Infinity });
export const useToolchains = () => useQuery({ queryKey: keys.toolchains, queryFn: get("/v1/toolchains"), staleTime: Infinity });

/** Context for `displayVerdict` fallbacks on servers that do not report staleness. */
export function useVerdictContext(): VerdictContext {
  const caps = useCapabilities();
  const tc = useToolchains();
  return { toolchain: tc.data ?? null, defaultMaxVectorItems: caps.data?.defaultProfile?.maxVectorItems };
}

export const useProjects = () => useQuery({ queryKey: keys.projects, queryFn: all("/v1/projects") });
export const useProject = (id: string, enabled = true) => useQuery({ queryKey: keys.project(id), queryFn: get(`/v1/projects/${id}`), enabled });
export const useSchemas = (pid: string) => useQuery({ queryKey: keys.schemas(pid), queryFn: all(`/v1/projects/${pid}/schemas`) });
export const useSchemaRevisions = (sid: string) => useQuery({ queryKey: keys.schemaRevisions(sid), queryFn: all(`/v1/schemas/${sid}/revisions`) });
export const useSchemaRevision = (rid: string | null | undefined) =>
  useQuery({ queryKey: keys.schemaRevision(rid ?? ""), queryFn: get(`/v1/schema-revisions/${rid}`), enabled: !!rid, staleTime: Infinity });
export const useMappings = (pid: string) => useQuery({ queryKey: keys.mappings(pid), queryFn: all(`/v1/projects/${pid}/mappings`) });
export const useMapping = (id: string, enabled = true) => useQuery({ queryKey: keys.mapping(id), queryFn: get(`/v1/mappings/${id}`), enabled });
export const useMappingRevisions = (id: string, enabled = true) => useQuery({ queryKey: keys.mappingRevisions(id), queryFn: all(`/v1/mappings/${id}/revisions`), enabled });
export const useVersions = (mid: string, enabled = true) => useQuery({ queryKey: keys.versions(mid), queryFn: all(`/v1/mappings/${mid}/versions`), enabled });
export const useVersion = (vid: string | null | undefined) =>
  useQuery({ queryKey: ["version", vid ?? ""], queryFn: get(`/v1/mapping-versions/${vid}`), enabled: !!vid, staleTime: Infinity });
export const usePlan = (vid: string, enabled: boolean) => useQuery({ queryKey: keys.plan(vid), queryFn: get(`/v1/mapping-versions/${vid}/obligations`), enabled, staleTime: Infinity });

/** Jobs of a mapping version; refreshed while one of them is still running. */
export const useVersionJobs = (vid: string) =>
  useQuery({
    queryKey: keys.versionJobs(vid),
    queryFn: all(`/v1/mapping-versions/${vid}/jobs`),
    refetchInterval: (q) => ((q.state.data ?? []).some((j: any) => jobRefetchInterval(j) !== false) ? 2_000 : false),
  });

/** A job, polled until it reaches a terminal state. */
export const useJob = (id: string) =>
  useQuery({ queryKey: keys.job(id), queryFn: get<Record<string, any>>(`/v1/verification-jobs/${id}`), refetchInterval: (q) => jobRefetchInterval(q.state.data) });

/** Full job documents for ids, for listings that do not carry staleness yet. */
export const useJobDetails = (ids: string[]) =>
  useQueries({ queries: ids.map((id) => ({ queryKey: keys.job(id), queryFn: get(`/v1/verification-jobs/${id}`), refetchInterval: (q: any) => jobRefetchInterval(q.state.data) })) });

/** A mutation that invalidates `invalidate` once it succeeds. */
export function useAction<V, R = any>(fn: (v: V) => Promise<R>, invalidate: (v: V, r: R) => QueryKey[] = () => []) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onSuccess: async (r, v) => {
      await Promise.all(invalidate(v, r).map((queryKey) => qc.invalidateQueries({ queryKey })));
    },
  });
}
