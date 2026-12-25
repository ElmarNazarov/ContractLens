// Settings shared by the Playwright configuration, the team server's start (team.setup.ts) and
// the team tests.
export const TEAM_WEB_PORT = Number(process.env.CL_TEAM_WEB_PORT ?? 3100);
export const TEAM_API_PORT = Number(process.env.CL_TEAM_API_PORT ?? 8180);
/** Holds the generated tokens, by principal, for the test workers. */
export const TOKENS_ENV = "CL_TEAM_TOKENS";

/** `outsider` has a valid token and is a member of no project. */
export const PRINCIPALS = ["lead", "dev", "reviewer", "outsider"] as const;
export type Principal = (typeof PRINCIPALS)[number];
