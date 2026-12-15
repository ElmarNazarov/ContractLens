// Job polling rules shared by the query hooks. Kept free of imports for unit tests.

export const JOB_STATES = ["queued", "running", "succeeded", "failed", "cancelled"] as const;
export const TERMINAL: readonly string[] = ["succeeded", "failed", "cancelled"];
export const POLL_MS = 800;

export const isTerminal = (job: { state?: unknown } | null | undefined): boolean => !!job && TERMINAL.includes(String(job.state));

/** TanStack Query `refetchInterval`: poll until the job reaches a terminal state. */
export const jobRefetchInterval = (job: { state?: unknown } | null | undefined): number | false => (isTerminal(job) ? false : POLL_MS);
