// Governance components: confirmations, refusals, lossless limits and the one-time token
// (CL-FR-01, CL-FR-10, CL-FR-37, CL-NFR-17).
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { describe, expect, test, vi } from "vitest";
import { ApiError } from "@/lib/api";
import { callerOf } from "@/lib/access";
import { I18nProvider } from "@/lib/i18n";
import { makeQueryClient } from "@/lib/queries";
import { Members, ServicePrincipals } from "@/app/components/gov/Members";
import { PolicyForm } from "@/app/components/gov/Policy";
import { Quota } from "@/app/components/gov/Quota";
import { ChangeList, ConfirmButton, Refusal, StateBadge } from "@/app/components/gov/shared";

const wrap = (ui: ReactNode, client: QueryClient = makeQueryClient()) =>
  render(<QueryClientProvider client={client}><I18nProvider initial="en">{ui}</I18nProvider></QueryClientProvider>);

const project = { id: "prj_1", members: { ann: "Owner", bob: "Admin", rae: "Reviewer", dev: "Developer" } };
const policy = { aiConsent: "off", allowSelfApproval: false, requireVerified: true, strictGate: true, requireSignature: false, domainReviewers: [], retention: { evidenceDays: 30, rawDays: 7, auditDays: 90 }, version: 1 };

function serve(routes: Record<string, string>) {
  const sent: Array<{ method: string; url: string; body: string }> = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input).replace(/^\/api/, "").replace(/\?.*$/, "");
    const method = init?.method ?? "GET";
    if (method !== "GET") sent.push({ method, url, body: String(init?.body ?? "") });
    const body = routes[`${method} ${url}`];
    return body === undefined ? new Response('{"code":"POLICY_DENIED","detail":"no"}', { status: 403 }) : new Response(body, { status: 200 });
  });
  return sent;
}

describe("decisions", () => {
  test("a confirmation with a reason cannot be sent without one", async () => {
    const user = userEvent.setup();
    const onConfirm = vi.fn();
    wrap(<ConfirmButton label="Revoke" confirm="Really revoke" text="Cannot be undone" reasonLabel="Reason" onConfirm={onConfirm} />);
    await user.click(screen.getByRole("button", { name: "Revoke" }));
    const send = screen.getByRole("button", { name: "Really revoke" }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    await user.type(screen.getByLabelText("Reason"), "   ");
    expect(send.disabled).toBe(true);
    await user.type(screen.getByLabelText("Reason"), "wrong unit ");
    await user.click(send);
    expect(onConfirm).toHaveBeenCalledExactlyOnceWith("wrong unit");
  });

  test("an approval is never shown as a proof", () => {
    const { container } = wrap(<StateBadge s="approved" />);
    expect(container.innerHTML).not.toMatch(/PROVED|verified/);
    expect(screen.getByText("approved").className).toContain("state-approved");
  });

  test("the server's refusal is shown verbatim; refused weakenings are listed", () => {
    const { rerender } = wrap(<Refusal error={new ApiError(403, "POLICY_DENIED", "separation of duties: not yours")} />);
    expect(screen.getByRole("alert").textContent).toContain("separation of duties: not yours");
    const weak = new ApiError(403, "APPROVAL_REQUIRED", "weakens", [{ kind: "loss_allowed", at: "/lossPolicy/allow/memo", detail: "losing 'memo' is allowed" }] as never);
    rerender(<QueryClientProvider client={makeQueryClient()}><I18nProvider initial="en"><Refusal error={weak} /></I18nProvider></QueryClientProvider>);
    expect(screen.getByRole("alert").textContent).toContain("/lossPolicy/allow/memo");
  });

  test("each change states its effect in words and both values", () => {
    wrap(<ChangeList label="Changes" changes={[{ effect: "weakens", kind: "tolerance_widened", at: "/preserve/amount", before: null, after: "0.010" }]} />);
    const item = within(screen.getByRole("list", { name: "Changes" })).getByRole("listitem");
    expect(item.textContent).toMatch(/Weakens.*Larger tolerance.*Before.*not set.*After.*0\.010/);
  });
});

describe("settings", () => {
  test("an Admin cannot change the parts reserved to an Owner", () => {
    wrap(<PolicyForm onConflict={() => {}} policy={policy} project={project} caller={callerOf(project, null, "bob")} />);
    const self = screen.getByLabelText("Authors may approve their own work");
    expect(self.closest("fieldset")!.disabled).toBe(true);
    expect(screen.getByText("Only an Owner can change this part.")).toBeTruthy();
    expect(screen.getByLabelText("Forbid unproved exports entirely").closest("fieldset")!.disabled).toBe(false);
  });

  test("relaxing a safeguard needs an explicit agreement", async () => {
    const user = userEvent.setup();
    const sent = serve({ "PUT /v1/projects/prj_1/policy": "{}" });
    wrap(<PolicyForm onConflict={() => {}} policy={policy} project={project} caller={callerOf(project, null, "ann")} />);
    const save = screen.getByRole("button", { name: "Save policy" }) as HTMLButtonElement;
    await user.click(screen.getByLabelText("Forbid unproved exports entirely"));
    expect(save.disabled).toBe(true);
    await user.click(screen.getByLabelText("I understand that this relaxes a safeguard"));
    await user.click(save);
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(JSON.parse(sent[0].body)).toEqual({ baseVersion: 1, strictGate: false });
  });

  test("an Admin is offered no Owner or Admin role, and cannot touch those members", () => {
    wrap(<Members project={project} caller={callerOf(project, null, "bob")} />);
    const role = screen.getByLabelText("Role of dev") as HTMLSelectElement;
    expect([...role.options].map((o) => o.value)).toEqual(["Reviewer", "Developer", "Operator", "Service"]);
    expect(screen.queryByLabelText("Role of ann")).toBeNull();
    expect(screen.queryByLabelText("Role of bob")).toBeNull();
  });

  test("a service token stays out of every cache and disappears when dismissed", async () => {
    const user = userEvent.setup();
    const client = makeQueryClient();
    serve({
      "GET /v1/projects/prj_1/service-principals": '{"items":[],"nextCursor":null}',
      "POST /v1/projects/prj_1/service-principals": '{"id":"svp_1","name":"ci","token":"clsp_x_not-a-real-secret"}',
    });
    wrap(<ServicePrincipals projectId="prj_1" caller={callerOf(project, null, "ann")} />, client);
    await user.type(await screen.findByLabelText("Name"), "ci");
    await user.click(screen.getByRole("button", { name: "Create" }));
    expect(await screen.findByText("clsp_x_not-a-real-secret")).toBeTruthy();
    expect(JSON.stringify([{ ...localStorage }, { ...sessionStorage }, client.getQueryCache().getAll().map((q) => q.state.data)])).not.toContain("not-a-real-secret");
    await user.click(screen.getByRole("button", { name: "I stored it, hide it" }));
    expect(screen.queryByText("clsp_x_not-a-real-secret")).toBeNull();
    await waitFor(() => expect(JSON.stringify(client.getMutationCache().getAll().map((m) => m.state.data ?? null))).not.toContain("not-a-real-secret"));
  });

  test("quota limits are sent as exact numbers, empty ones as the default", async () => {
    const user = userEvent.setup();
    const q = '{"projectId":"prj_1","limits":{"maxQueuedJobs":10,"maxRunningJobs":4,"maxStorageBytes":9007199254740993,"maxModelCallsPerDay":200},"overrides":{"maxStorageBytes":9007199254740993},"usage":{"storageBytes":5,"modelCallsToday":0}}';
    const sent = serve({ "GET /v1/projects/prj_1/quota": q, "GET /v1/worker-pools": '{"pools":[]}', "PUT /v1/projects/prj_1/quota": q });
    wrap(<Quota projectId="prj_1" />);
    await user.type(await screen.findByLabelText("Running jobs", { selector: "input" }), "2");
    await user.click(screen.getByRole("button", { name: "Save limits" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0].body).toBe('{"maxQueuedJobs":null,"maxRunningJobs":2,"maxStorageBytes":9007199254740993,"maxModelCallsPerDay":null}');
  });
});
