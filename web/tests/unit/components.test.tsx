// Component tests (Testing Library): what users see for stale verdicts, checks with notes,
// exact witnesses, read-only repairs, artifact previews, synthetic tests, the schema tree
// and the job poller (CL-FR-32, CL-NFR-19, CL-NFR-17).
import { act, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import type { ReactNode } from "react";
import { describe, expect, test, vi } from "vitest";
import { I18nProvider } from "@/lib/i18n";
import { parse } from "@/lib/json";
import { displayVerdict } from "@/lib/verdict";
import { makeQueryClient, useJob } from "@/lib/queries";
import { VerdictBadge } from "@/app/ui";
import { CheckResult, DiagnosticsList } from "@/app/components/Diagnostics";
import { CounterexampleLab } from "@/app/components/Witness";
import { Artifacts, CompileForm, SyntheticTest } from "@/app/components/Adapter";
import { SchemaViewer } from "@/app/components/SchemaViewer";
import { ObligationGroups, StatusSummary } from "@/app/components/Obligations";

const wrap = (ui: ReactNode, lang: "en" | "ru" = "en") => render(<I18nProvider initial={lang}>{ui}</I18nProvider>);

function mockFetch(handler: (url: string, init?: RequestInit) => { status?: number; body: string | Uint8Array }) {
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const { status = 200, body } = handler(String(input), init);
    return new Response(body as unknown as BodyInit, { status });
  });
}

describe("verdict badges", () => {
  test("a stale verified job is never shown green", () => {
    const job = { state: "succeeded", result: { verdict: "verified" }, stale: true, staleReason: "schema erp drifted" };
    wrap(<VerdictBadge v={displayVerdict(job)} />);
    const badge = screen.getByText("Stale: verify again");
    expect(badge.className).toContain("v-stale");
    expect(badge.className).not.toContain("v-verified");
    expect(badge.getAttribute("title")).toBe("schema erp drifted");
  });

  test("a verified job that cannot gate compilation is not green", () => {
    const job = { state: "succeeded", result: { verdict: "verified" }, stale: false, gate: { eligible: false, reason: "narrowed profile" } };
    wrap(<VerdictBadge v={displayVerdict(job)} />);
    expect(screen.getByText("Verified within a narrowed profile").className).toContain("v-limited");
  });

  test("an inconclusive job uses the inconclusive class, in Russian too", () => {
    wrap(<VerdictBadge v={displayVerdict({ state: "succeeded", result: { verdict: "inconclusive" } })} />, "ru");
    expect(screen.getByText("Не определено").className).toContain("v-inconclusive");
  });
});

describe("type check results", () => {
  const warning = { code: "TYPE_MAY_BE_MISSING", severity: "warning", message: "customer.email may be missing", path: "mapping.email", span: { line: 7, col: 5 } };

  test("warnings make 'checks out with notes', not a plain pass", () => {
    wrap(<CheckResult diagnostics={[warning]} />);
    const box = screen.getByRole("status");
    expect(box.dataset.check).toBe("notes");
    expect(box.className).not.toContain("ok");
    expect(within(box).getByText(/Types check out with notes/)).toBeTruthy();
    expect(within(box).getByText("Required field may be missing:")).toBeTruthy();
  });

  test("errors come first and a location button jumps to line and column", async () => {
    const jump = vi.fn();
    const error = { code: "DSL_UNKNOWN_OP", severity: "error", message: "unknown op", span: { line: 9, col: 19 } };
    wrap(<DiagnosticsList diagnostics={[warning, error]} onJump={jump} />);
    const items = screen.getAllByRole("listitem");
    expect(items[0].textContent).toContain("DSL_UNKNOWN_OP");
    await userEvent.click(screen.getByRole("button", { name: "line 9, column 19" }));
    expect(jump).toHaveBeenCalledWith(9, 19);
  });

  test("a diagnostic without a span says so", () => {
    wrap(<DiagnosticsList diagnostics={[{ code: "TYPE_UNKNOWN_FIELD", message: "no field x" }]} />, "ru");
    expect(screen.getByText("без места в исходнике")).toBeTruthy();
  });
});

describe("Counterexample Lab", () => {
  // The witness text as the server sends it: amounts are exact decimals.
  const job = parse(`{
    "id": "job1", "state": "succeeded", "verdict": "rejected",
    "result": {
      "report": {
        "profile": {"maxVectorItems": 8, "timeoutMs": 10000, "memoryMb": 2048, "maxObligations": 200, "totalBudgetMs": 120000},
        "results": [{
          "id": "collision:status", "kind": "collision", "status": "COUNTEREXAMPLE",
          "witness": {
            "inputs": [
              {"amount": 0.10, "status": "OPEN", "note": {"$missing": true}, "big": 9007199254740993},
              {"amount": 0.10, "status": "CLOSED", "note": null, "big": 9007199254740993}
            ],
            "observed": {"state": "ACTIVE", "total": 0.10},
            "explanation": "status OPEN and CLOSED both map to ACTIVE",
            "validated": true
          }
        }]
      },
      "repairs": [{"obligation": "collision:status", "kind": "preserve", "summary": "Map CLOSED to its own target value", "patch": "status: {map: {CLOSED: CLOSED}}", "weakensContract": true, "requiresReview": true, "requiresRerun": true}]
    }
  }`) as Record<string, any>;

  test("shows exact numbers, Missing apart from null, and the differing path", () => {
    wrap(<CounterexampleLab job={job} obligationId="collision:status" />);
    const inputs = screen.getAllByRole("table")[0];
    expect(within(inputs).getAllByText("0.10").length).toBe(2);
    expect(within(inputs).getAllByText("9007199254740993").length).toBe(2);
    expect(within(inputs).queryByText("0.1")).toBeNull();
    expect(within(inputs).getByText("Missing").className).toContain("cell-missing");
    expect(within(inputs).getByText("null").className).toContain("cell-null");
    const statusRow = within(inputs).getByText("status").closest("tr")!;
    expect(statusRow.className).toBe("differs");
    expect(within(statusRow).getByText("differs")).toBeTruthy();
    const amountRow = within(inputs).getByText("amount").closest("tr")!;
    expect(amountRow.className).toBe("");
    expect(screen.getByText("Shared target of both inputs (exact loss)")).toBeTruthy();
    expect(screen.getByText("Decoded from the solver model and replayed by the reference interpreter.")).toBeTruthy();
  });

  test("repairs are read-only and flag a weakened contract", () => {
    wrap(<CounterexampleLab job={job} obligationId="collision:status" />);
    expect(screen.getByText("Weakens the contract: a reviewer must approve it")).toBeTruthy();
    expect(screen.getByText("status: {map: {CLOSED: CLOSED}}")).toBeTruthy();
    const buttons = screen.getAllByRole("button").map((b) => b.textContent ?? "");
    expect(buttons.every((b) => /Copy/.test(b))).toBe(true);
    expect(buttons.some((b) => /apply/i.test(b))).toBe(false);
  });

  test("an unvalidated solver witness is not shown", () => {
    const j = structuredClone(job);
    j.result.report.results[0].witness.validated = false;
    wrap(<CounterexampleLab job={j} obligationId="collision:status" />);
    expect(screen.getByText("No replayed counterexample is recorded for this obligation.")).toBeTruthy();
    expect(screen.queryByText("0.10")).toBeNull();
  });

  test("an empirical witness says it was found by sampling, not a proof", () => {
    const j = structuredClone(job);
    const r = j.result.report.results[0];
    r.status = "UNKNOWN";
    r.empirical = { status: "TESTED_FAIL", samples: 300, witness: r.witness };
    delete r.witness;
    wrap(<CounterexampleLab job={j} obligationId="collision:status" />);
    expect(screen.getAllByText("Counterexample found by sampling, not a proof").length).toBeGreaterThan(0);
    expect(screen.queryByText("This replayed counterexample makes the verdict Rejected.")).toBeNull();
  });
});

describe("obligations", () => {
  const results = [
    { id: "totality", kind: "totality", status: "PROVED", narrowed: ["items has at most 4 entries"] },
    { id: "collision:status", kind: "collision", status: "COUNTEREXAMPLE", witness: { inputs: [{}, {}], observed: {}, explanation: "x", validated: true } },
    { id: "roundtrip_left", kind: "roundtrip_left", status: "UNKNOWN", reason: "uses runtime-only op regex_match", empirical: { status: "TESTED_PASS", samples: 300 } },
  ];

  test("a narrowed proof is marked scoped, never plain proved", () => {
    wrap(<ObligationGroups jobId="j" results={results} />);
    const scoped = screen.getByText("Proved in a narrowed scope");
    expect(scoped.className).toContain("t-PROVED-scoped");
    expect(screen.queryByText("Proved")).toBeNull();
    expect(screen.getByText("items has at most 4 entries")).toBeTruthy();
  });

  test("UNKNOWN keeps its reason verbatim and links to the proof fragment", () => {
    wrap(<ObligationGroups jobId="j" results={results} />);
    expect(screen.getByText("uses runtime-only op regex_match")).toBeTruthy();
    const link = screen.getByRole("link", { name: /proof fragment/ });
    expect(link.getAttribute("href")).toBe("#proof-fragment");
    expect(screen.getByText("Passed (sampled, not a proof)")).toBeTruthy();
  });

  test("the status summary links each count to the first row with that status", () => {
    wrap(<StatusSummary results={results} />);
    const nav = screen.getByRole("list", { name: "Obligations by status" });
    const links = within(nav).getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toContain("#ob-collision_status");
  });
});

describe("adapters", () => {
  const job = {
    id: "c1",
    input: { versionId: "v1" },
    result: {
      verificationJobId: "job-verify",
      artifacts: [
        { path: "ts/index.mjs", target: "typescript", sha256: "a".repeat(64), size: 40 },
        { path: "wasm/mapping.wasm", target: "wasm", sha256: "b".repeat(64), size: 1000 },
      ],
      differential: { cases: 200, backend: "wasm+interpreter" },
    },
  };

  test("a preview shows source as text and never as markup", async () => {
    const src = '<img src=x onerror="alert(1)"><script>alert(2)</script>';
    mockFetch(() => ({ body: new TextEncoder().encode(src) }));
    const { container } = wrap(<Artifacts job={job} />);
    // jsdom joins the visible label and the screen-reader path without the space browsers keep.
    expect(screen.getAllByRole("button", { name: /^Preview/ }).length).toBe(1);
    await userEvent.click(screen.getByRole("button", { name: /^Preview\s*ts\/index\.mjs$/ }));
    const pre = await screen.findByLabelText("Preview of ts/index.mjs");
    expect(pre.textContent).toBe(src);
    expect(container.querySelector("img, script")).toBeNull();
    expect(screen.getByText("a".repeat(64), { exact: false })).toBeTruthy();
    expect(screen.getByRole("link", { name: "job-verify" }).getAttribute("href")).toBe("/jobs/job-verify");
    expect(screen.getByText("200 cases, backend wasm+interpreter")).toBeTruthy();
  });

  test("compile warns when no current verified result gates the version", () => {
    wrap(<CompileForm eligible={false} onCompile={() => {}} />);
    expect(screen.getByRole("note").textContent).toContain("Compilation needs a current verified result");
    expect(screen.getAllByRole("checkbox").length).toBe(3);
  });

  test("the synthetic test is labelled empirical and sends exact numbers", async () => {
    const run = vi.fn(async () => ({ fixturesPassed: 1, fixturesFailed: [], differentialCases: 50, differentialMismatches: [], backend: "wasm" }));
    wrap(<SyntheticTest versionId="v1" run={run} />);
    expect(screen.getByText("Synthetic fixtures only: do not paste real or personal data.")).toBeTruthy();
    const area = screen.getByLabelText("Fixtures (JSON)");
    await userEvent.clear(area);
    await userEvent.click(area);
    await userEvent.paste('[{"name": "a", "input": {"amount": 0.10}}]');
    const samples = screen.getByLabelText(/Generated differential cases/);
    await userEvent.clear(samples);
    await userEvent.type(samples, "50");
    await userEvent.click(screen.getByRole("button", { name: "Run test" }));
    const report = await screen.findByTestId("test-report");
    expect(report.textContent).toContain("Empirical test, not a proof");
    expect(report.className).toBe("panel-empirical");
    const body = (run.mock.calls[0] as unknown[])[0] as { fixtures: Array<{ input: { amount: unknown } }>; samples: number };
    expect(String(body.fixtures[0].input.amount)).toBe("0.10");
    expect(body.samples).toBe(50);
  });

  test("the synthetic test refuses more than 2000 samples", async () => {
    wrap(<SyntheticTest versionId="v1" run={vi.fn()} />);
    const samples = screen.getByLabelText(/Generated differential cases/);
    await userEvent.clear(samples);
    await userEvent.type(samples, "2001");
    expect((screen.getByRole("button", { name: "Run test" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("schema viewer", () => {
  const ir = parse(`{
    "kind": "contractlens.schema-ir/v1", "name": "erp", "format": "jsonschema",
    "entities": {"Order": {"kind": "record", "closed": true, "fields": [
      {"name": "id", "type": {"kind": "int", "min": -9223372036854775808, "max": 9223372036854775807}, "required": true, "nullable": false, "source": {"pointer": "/properties/id"}},
      {"name": "amount", "type": {"kind": "decimal", "precision": 12, "scale": 2, "min": "0.10"}, "required": true, "nullable": false, "source": {"pointer": "/properties/amount"}},
      {"name": "blob", "type": {"kind": "opaque", "reason": "oneOf is not supported"}, "required": false, "nullable": false, "source": {"pointer": "/properties/blob"}}
    ]}},
    "unsupported": [{"path": "/properties/blob/oneOf", "keyword": "oneOf", "value": [], "reason": "union types"}]
  }`) as Record<string, any>;

  test("shows exact i64 and decimal bounds and unsupported paths inline", () => {
    wrap(<SchemaViewer ir={ir} label="erp" />);
    expect(screen.getByText("min -9223372036854775808")).toBeTruthy();
    expect(screen.getByText("max 9223372036854775807")).toBeTruthy();
    expect(screen.getByText("min 0.10")).toBeTruthy();
    expect(screen.getByText("Unsupported type, kept opaque: oneOf is not supported")).toBeTruthy();
    expect(screen.getByText(/Unsupported oneOf: union types/)).toBeTruthy();
  });

  test("is a tree operated with arrow keys", async () => {
    wrap(<SchemaViewer ir={ir} label="erp" />);
    const tree = screen.getByRole("tree", { name: "erp" });
    const items = within(tree).getAllByRole("treeitem");
    expect(items[0].getAttribute("tabindex")).toBe("0");
    expect(items.slice(1).every((i) => i.getAttribute("tabindex") === "-1")).toBe(true);
    items[0].focus();
    await userEvent.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(within(tree).getAllByRole("treeitem")[1]);
    await userEvent.keyboard("{Home}{ArrowLeft}");
    expect(within(tree).getAllByRole("treeitem")[0].getAttribute("aria-expanded")).toBe("false");
    expect(within(tree).getAllByRole("treeitem").length).toBe(1);
    await userEvent.keyboard("{ArrowRight}");
    expect(within(tree).getAllByRole("treeitem").length).toBe(4);
    await userEvent.keyboard("{End}");
    expect(document.activeElement?.textContent).toContain("blob");
  });
});

describe("job polling", () => {
  test("polls while the job runs and stops at a terminal state", async () => {
    const states = ["queued", "running", "succeeded"];
    let calls = 0;
    mockFetch(() => ({ body: JSON.stringify({ id: "j", state: states[Math.min(calls++, states.length - 1)] }) }));
    const qc = makeQueryClient();
    const { result } = renderHook(() => useJob("j"), { wrapper: ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider> });
    await waitFor(() => expect(result.current.data?.state).toBe("succeeded"), { timeout: 4000 });
    const seen = calls;
    await act(() => new Promise((r) => setTimeout(r, 1200)));
    expect(calls).toBe(seen);
    qc.clear();
  });
});

describe("source rules", () => {
  test("no HTML injection or evaluation anywhere in the UI", () => {
    const root = join(__dirname, "..", "..");
    const files: string[] = [];
    const walk = (d: string) => readdirSync(d).forEach((f) => { const p = join(d, f); if (statSync(p).isDirectory()) walk(p); else if (/\.tsx?$/.test(p)) files.push(p); });
    walk(join(root, "app"));
    walk(join(root, "lib"));
    for (const f of files) {
      const s = readFileSync(f, "utf8");
      expect(s, f).not.toMatch(/dangerouslySetInnerHTML|innerHTML\s*=|\beval\(|new Function\(/);
    }
  });
});
