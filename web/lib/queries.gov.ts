"use client";
// Server state of the governance screens: policy, approval requests, annotation sets,
// members, service principals, quota and audit (CL-FR-01, CL-FR-08, CL-FR-10, CL-FR-37).
import { useSyncExternalStore } from "react";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient, type QueryKey } from "@tanstack/react-query";
import { callerOf, type Caller } from "./access";
import { api, ApiError, token } from "./api";
import { allItems } from "./listing";
import { useProject } from "./queries";

type Json = Record<string, any>;

export const govKeys = {
  policy: (pid: string) => ["policy", pid] as const,
  policyVersions: (pid: string) => ["policyVersions", pid] as const,
  approvals: (pid: string) => ["approvals", pid] as const,
  approval: (id: string) => ["approval", id] as const,
  annotationSets: (rid: string) => ["annotationSets", rid] as const,
  servicePrincipals: (pid: string) => ["servicePrincipals", pid] as const,
  quota: (pid: string) => ["quota", pid] as const,
  operator: ["operator"] as const,
  audit: (pid: string) => ["audit", pid] as const,
  revisionOwner: (pid: string, rid: string) => ["revisionOwner", pid, rid] as const,
};

const all = (path: string) => allItems<Json>((c) => api("GET", `${path}?limit=200${c ? `&cursor=${encodeURIComponent(c)}` : ""}`));

/** `null` when the caller's role does not allow the listing; other errors are thrown. */
async function orDenied<T>(p: Promise<T>): Promise<T | null> {
  try {
    return await p;
  } catch (e) {
    if (e instanceof ApiError && e.status === 403) return null;
    throw e;
  }
}

export const usePolicy = (pid: string | undefined) => useQuery({ queryKey: govKeys.policy(pid ?? ""), queryFn: () => api<Json>("GET", `/v1/projects/${pid}/policy`), enabled: !!pid });
export const usePolicyVersions = (pid: string) => useQuery({ queryKey: govKeys.policyVersions(pid), queryFn: () => all(`/v1/projects/${pid}/policy/versions`) });
export const useApprovals = (pid: string) => useQuery({ queryKey: govKeys.approvals(pid), queryFn: () => all(`/v1/projects/${pid}/approval-requests`) });
export const useApproval = (id: string) => useQuery({ queryKey: govKeys.approval(id), queryFn: () => api<Json>("GET", `/v1/approval-requests/${id}`) });
export const useAnnotationSets = (rid: string | undefined) => useQuery({ queryKey: govKeys.annotationSets(rid ?? ""), queryFn: () => all(`/v1/schema-revisions/${rid}/annotation-sets`), enabled: !!rid });
/** The project's service principals, or null when the caller may not manage the project. */
export const useServicePrincipals = (pid: string | undefined) => useQuery({ queryKey: govKeys.servicePrincipals(pid ?? ""), queryFn: () => orDenied(all(`/v1/projects/${pid}/service-principals`)), enabled: !!pid });
export const useQuota = (pid: string) => useQuery({ queryKey: govKeys.quota(pid), queryFn: () => api<Json>("GET", `/v1/projects/${pid}/quota`) });
/** Whether the caller is an instance operator (the worker pools are listed only to one). */
export const useOperator = () => useQuery({ queryKey: govKeys.operator, queryFn: async () => (await orDenied(api("GET", "/v1/worker-pools"))) !== null });

/** Audit events, one page at a time, oldest first as the server orders them. */
export const useAudit = (pid: string, enabled: boolean) =>
  useInfiniteQuery({
    queryKey: govKeys.audit(pid),
    queryFn: ({ pageParam }) => api<{ items: Json[]; nextCursor: string | null }>("GET", `/v1/projects/${pid}/audit?limit=200${pageParam ? `&cursor=${encodeURIComponent(pageParam)}` : ""}`),
    initialPageParam: "",
    getNextPageParam: (p) => p.nextCursor ?? undefined,
    enabled,
  });

/** The mapping a revision belongs to. Approval requests name the revision only, and there is
 *  no endpoint for a single revision, so the project's mappings are searched. */
export const useRevisionOwner = (pid: string | undefined, rid: string | undefined) =>
  useQuery({
    queryKey: govKeys.revisionOwner(pid ?? "", rid ?? ""),
    enabled: !!pid && !!rid,
    staleTime: Infinity,
    queryFn: async (): Promise<string | null> => {
      for (const m of await all(`/v1/projects/${pid}/mappings`)) {
        if ((await all(`/v1/mappings/${m.id}/revisions`)).some((r) => r.id === rid)) return String(m.id);
      }
      return null;
    },
  });

// The caller's id as the server wrote it on a document created here. Kept in memory for the
// current token only. Screens that are open when it is learned are drawn again with it.
let learned: { token: string | null; id: string } | null = null;
const watchers = new Set<() => void>();
const watch = (f: () => void) => { watchers.add(f); return () => { watchers.delete(f); }; };
export function learnCaller(doc: Json | null | undefined): void {
  const id = doc?.requestedBy ?? doc?.createdBy;
  if (typeof id !== "string") return;
  learned = { token: token(), id };
  watchers.forEach((f) => f());
}
const knownId = () => (learned && learned.token === token() ? learned.id : null);

/** The caller's possible roles in a project (see lib/access). */
export function useCaller(pid: string | undefined): Caller {
  const project = useProject(pid ?? "", !!pid);
  const sps = useServicePrincipals(pid);
  const id = useSyncExternalStore(watch, knownId, () => null);
  return callerOf(project.data, sps.data === undefined ? null : sps.data !== null, id);
}

/** A governance mutation: invalidates `invalidate` (and the audit trail of the project) and
 *  keeps nothing in the mutation cache afterwards, so a token shown once is not retained. */
export function useGovAction<V, R = any>(fn: (v: V) => Promise<R>, invalidate: (v: V, r: R) => QueryKey[] = () => []) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: fn,
    gcTime: 0,
    onSuccess: async (r, v) => {
      await Promise.all([["audit"], ...invalidate(v, r)].map((queryKey) => qc.invalidateQueries({ queryKey })));
    },
    onError: async (e, v) => {
      // Someone else changed it first: show the state it is in now.
      if (e instanceof ApiError && e.status === 409) await Promise.all(invalidate(v, undefined as R).map((queryKey) => qc.invalidateQueries({ queryKey })));
    },
  });
}

/** The caller, project and policy of a screen, for deciding which controls to offer. */
export function usePolicyContext(pid: string | undefined) {
  const project = useProject(pid ?? "", !!pid);
  const policy = usePolicy(pid);
  return { caller: useCaller(pid), project: project.data as Json | undefined, policy: policy.data, error: project.error ?? policy.error };
}
