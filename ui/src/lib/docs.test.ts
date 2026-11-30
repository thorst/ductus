import { describe, expect, it } from "vitest";
import {
  dateText,
  isWebUrl,
  entryNamed,
  fieldsFor,
  missingCounts,
  texts,
  type DocsEntry,
  type DocsField,
  type DocsReport,
} from "./docs";

const field = (key: string, over: Partial<DocsField> = {}): DocsField => ({
  key,
  title: key,
  type: "text",
  values: [],
  required: false,
  applies_to: ["interface"],
  offered: [],
  of: 0,
  missing: 0,
  ...over,
});
const entry = (
  name: string,
  custom: Record<string, unknown>,
  missing: string[] = [],
  level = "interface",
): DocsEntry => ({
  level,
  name,
  interface: level === "resource" ? null : name.split(".")[0],
  custom,
  missing,
});

const baa = field("baa_signed", {
  type: "enum",
  values: ["yes", "no", "n/a"],
  required: true,
  applies_to: ["interface", "resource"],
  of: 4,
  missing: 2,
});
const downstream = field("downstream", { type: "list" });
const report: DocsReport = {
  fields: [baa, downstream, field("runbook", { applies_to: ["interface", "destination"] })],
  entries: [
    entry("adt", { baa_signed: "yes", downstream: ["lab", "billing"] }),
    entry("orders", { baa_signed: "no" }),
    entry("results", { baa_signed: "  " }, ["baa_signed"]),
    entry("adt.lab", { runbook: "https://w/x" }, [], "destination"),
    entry("api empi", {}, ["baa_signed"], "resource"),
  ],
  matched: 5,
  total: 5,
  problems: [],
  problem_count: 0,
};

describe("documentation values", () => {
  it("reads texts from text, lists and nothing", () => {
    expect(texts("PHI")).toEqual(["PHI"]);
    expect(texts("  ")).toEqual([]);
    expect(texts(["a", " ", "b"])).toEqual(["a", "b"]);
    expect(texts(undefined)).toEqual([]);
    expect(texts(5)).toEqual([]);
  });

  it("lists only required fields' gaps, as the engine counted them", () => {
    expect(missingCounts(report.fields)).toEqual([{ field: baa, missing: 2, of: 4 }]);
  });

  it("finds fields and entries by level and name", () => {
    expect(fieldsFor(report, "destination").map((f) => f.key)).toEqual(["runbook"]);
    expect(entryNamed(report, "destination", "adt.lab")?.custom.runbook).toBe("https://w/x");
    expect(entryNamed(report, "interface", "nope")).toBeUndefined();
  });

  it("links only http(s) addresses", () => {
    expect(isWebUrl("https://wiki.example.org/x")).toBe(true);
    expect(isWebUrl("http://10.1.2.3:8080")).toBe(true);
    expect(isWebUrl("javascript:alert(1)")).toBe(false);
    expect(isWebUrl("wiki")).toBe(false);
    expect(isWebUrl("https://")).toBe(false);
  });

  it("writes a date out, and anything else as written", () => {
    expect(dateText("2026-10-13")).toBe("Oct 13, 2026");
    expect(dateText("soon")).toBe("soon");
  });
});
