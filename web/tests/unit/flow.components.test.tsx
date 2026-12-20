// Analysis screens as users see them: graph and table say the same, the composition form is
// operable from the keyboard, long results are paged (CL-FR-25, CL-FR-26, CL-FR-32, CL-NFR-19).
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { describe, expect, test, vi } from "vitest";
import { Chain, CompositionForm, LossList } from "@/app/components/Composition";
import { Changes } from "@/app/components/DriftResult";
import { FieldGraph } from "@/app/components/FieldGraph";
import { losses } from "@/lib/composition";
import { fieldGraph } from "@/lib/fieldGraph";
import { I18nProvider } from "@/lib/i18n";
import { parse } from "@/lib/json";

const wrap = (ui: ReactNode, lang: "en" | "ru" = "en") => render(<I18nProvider initial={lang}>{ui}</I18nProvider>);

describe("field graph", () => {
  const f = (name: string) => ({ name, type: { kind: "string" }, required: true, nullable: false });
  const graph = (stale: boolean) => fieldGraph({
    spec: { source: "s", target: "t", mapping: { ref: { op: "field", path: "id" }, state: { op: "map_enum", value: { op: "field", path: "status" }, cases: {} } } },
    source: { entities: { A: { kind: "record", fields: [f("id"), f("status"), f("note")] } } },
    target: { entities: { B: { kind: "record", fields: [f("ref"), f("state")] } } },
    plan: ["collision:id", "collision:status"],
    job: {
      id: "job_1", kind: "verification", state: "succeeded", stale, input: {},
      result: { verdict: "rejected", report: { profile: { maxVectorItems: 8 }, results: [
        { id: "collision:id", kind: "collision", status: "PROVED" },
        { id: "collision:status", kind: "collision", status: "COUNTEREXAMPLE", witness: { inputs: [{}, {}], observed: {}, explanation: "x", validated: true } },
      ] } },
    },
  });

  test("the table repeats every state as text and links to the counterexample", () => {
    wrap(<FieldGraph graph={graph(false)} jobId="job_1" />);
    const table = screen.getByRole("table", { name: "Source fields, their targets and obligations" });
    const row = (name: string) => within(within(table).getByRole("rowheader", { name: new RegExp(`^${name}`) }).closest("tr")!);
    expect(row("id").getByText("Preserved (proved)")).toBeTruthy();
    expect(row("status").getByText("Loses information")).toBeTruthy();
    expect(row("note").getByText("Not mapped")).toBeTruthy();
    expect(row("status").getByRole("link", { name: /Open the counterexample/ }).getAttribute("href")).toBe("/jobs/job_1/witness/collision%3Astatus");
  });

  test("a field chosen from the keyboard shows its path and marks its target", async () => {
    const user = userEvent.setup();
    const { container } = wrap(<FieldGraph graph={graph(false)} jobId="job_1" />);
    const button = within(screen.getByRole("group", { name: /choose one/ })).getByRole("button", { name: /^status/ });
    button.focus();
    await user.keyboard("{Enter}");
    expect(button.getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("status", { name: "Selected field" }).textContent).toContain("through map_enum");
    expect(container.querySelectorAll(".graph-field.linked").length).toBe(1);
    expect(container.querySelector(".graph svg")!.getAttribute("aria-hidden")).toBe("true");
  });

  test("a stale result has no field in the proved colour, in Russian too", () => {
    const { container } = wrap(<FieldGraph graph={graph(true)} jobId="job_1" />, "ru");
    expect(container.querySelectorAll(".g-preserved, .t-PROVED").length).toBe(0);
    expect(screen.getAllByText("результат устарел").length).toBeGreaterThan(0);
  });
});

describe("drift changes", () => {
  const changes = Array.from({ length: 60 }, (_, i) => ({ entity: "Order", path: `f${i}`, kind: "range_changed", impact: i === 59 ? "breaking" : "widening", before: parse('{"max":0.10}'), after: null }));

  test("worst first, exact values, paged and filtered", async () => {
    const user = userEvent.setup();
    wrap(<Changes changes={changes} />);
    const rows = () => within(screen.getByRole("table")).getAllByRole("row").slice(1);
    expect(rows().length).toBe(25);
    expect(rows()[0].textContent).toContain("f59");
    expect(rows()[0].textContent).toContain('{"max":0.10}');
    expect(rows()[0].textContent).toContain("none");
    const next = screen.getByRole("button", { name: "Next" });
    await user.click(next);
    await user.click(next);
    expect(screen.getByText("Page 3 of 3, 60 in total")).toBeTruthy();
    expect(next.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(next);
    await user.click(next);
    expect(rows().length).toBe(10);
    await user.selectOptions(screen.getByLabelText("Show"), "breaking");
    expect(rows().length).toBe(1);
  });
});

describe("composition", () => {
  const v = (id: string, a: string, b: string, more: object = {}) => ({ id, revision: 1, sourceSchemaRevisionId: a, targetSchemaRevisionId: b, ...more });
  const mappings = [{ id: "m1", name: "shop-to-hub", versions: [v("v1", "s", "h")] }, { id: "m2", name: "hub-to-bi", versions: [v("v2", "h2", "b"), v("v3", "h", "b", { revokedAt: 5 })] }];

  test("hops are chosen, reordered with focus kept, and sent in order", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn();
    wrap(<CompositionForm mappings={mappings} busy={false} error={null} onCreate={onCreate} />);
    const run = screen.getByRole<HTMLButtonElement>("button", { name: "Verify the chain" });
    expect(run.disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Remove hop 1" }).disabled).toBe(true);
    await user.type(screen.getByLabelText("Composition name"), "chain");
    await user.selectOptions(screen.getByLabelText("Hop 1"), "v2");
    await user.selectOptions(screen.getByLabelText("Hop 2"), "v1");
    await user.click(screen.getByRole("button", { name: "Move hop 2 up" }));
    expect(document.activeElement).toBe(screen.getByLabelText("Hop 1"));
    expect(screen.getByRole("note").textContent).toContain("Hop 2 reads another schema revision than hop 1 writes");
    expect(screen.getAllByRole<HTMLOptionElement>("option", { name: /approval revoked/ })[0].disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: "Add a hop" }));
    expect(document.activeElement).toBe(screen.getByLabelText("Hop 3"));
    expect(run.disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: "Remove hop 3" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add a hop" }));
    await user.click(run);
    expect(onCreate).toHaveBeenCalledWith({ name: "chain", stages: ["v1", "v2"] });
  });

  test("the losing hop is named in the chain and in the loss list", () => {
    const found = losses([{ id: "collision:channel", kind: "collision", status: "COUNTEREXAMPLE", witness: { inputs: [{}, {}], observed: {}, explanation: "same target; first lost at hop 2 of 2", validated: true } }], 2);
    const versions = [{ mappingName: "shop-to-hub", mappingId: "m1", revision: 1 }, { mappingName: "hub-to-bi", mappingId: "m2", revision: 1 }];
    wrap(<><LossList losses={found} stages={["v1", "v2"]} versions={versions} jobId="job_1" /><Chain stages={["v1", "v2"]} versions={versions} losses={found} /></>);
    expect(screen.getByRole("heading", { name: "channel is lost at hop 2 of 2: hub-to-bi" })).toBeTruthy();
    const hops = within(screen.getByRole("list", { name: "Chain" })).getAllByRole("listitem");
    expect(hops[0].textContent).not.toContain("Loses");
    expect(hops[1].textContent).toContain("Loses: channel");
  });
});
