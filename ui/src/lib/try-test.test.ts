import { describe, expect, it } from "vitest";
import type { Schemas } from "@/api/client";
import { fixtureName, fixtureTest, identifier } from "./try-test";

const answer = (destinations: Partial<Schemas["TriedInfo"]>[], format = "hl7"): Schemas["TryAnswer"] => ({
  interface: "adt-in",
  format,
  received_at: "2026-12-15T07:00:00Z",
  loading: "",
  waited_ms: 0,
  destinations: destinations.map((d) => ({
    destination: "lab",
    decision: "sent",
    looked_up: false,
    console: "",
    ...d,
  })),
});
const day = new Date("2026-12-15T12:00:00Z");

describe("a test from a try", () => {
  it("asserts each destination's decision, importing its function", () => {
    const text = fixtureTest(
      answer([
        { destination: "lab", output: "MSH|^~\\&|A\rPID|1", function: { file: "transform.ts", name: "transform" } },
        {
          destination: "billing-west",
          decision: "filtered",
          reason: "not an admission",
          function: { file: "billing.ts", name: "billing" },
        },
        {
          destination: "adt",
          decision: "quarantined",
          reason: "no PID",
          function: { file: "transform.ts", name: "transform" },
        },
        { destination: "archive" },
      ]),
      "tried.hl7",
      day,
    );
    expect(text).toContain('import { expect, input, kill, test } from "@ductus/sdk";');
    expect(text).toContain('import { transform as lab } from "./transform.ts";');
    expect(text).toContain('import { billing as billing_west } from "./billing.ts";');
    expect(text).toContain('test("lab: tried.hl7 as tried on 2026-12-15", () => {');
    expect(text).toContain('expect(String(lab(input("tried.hl7")))).toBe("MSH|^~\\\\&|A\\rPID|1");');
    expect(text).toContain('expect(billing_west(input("tried.hl7"))).toEqual(kill("not an admission"));');
    expect(text).toContain('expect(() => adt(input("tried.hl7"))).toThrow("no PID");');
    // No code: nothing to call.
    expect(text).not.toContain("archive");
  });

  it("checks another format's output exists, and a drop without a reason is null", () => {
    const text = fixtureTest(
      answer(
        [
          { output: '{"a":1}', function: { file: "t.ts", name: "transform" } },
          { destination: "other", decision: "filtered", function: { file: "t.ts", name: "transform" } },
        ],
        "json",
      ),
      "x.json",
      day,
    );
    expect(text).toContain('// It sent: {"a":1}');
    expect(text).toContain('expect(lab(input("x.json"))).toBeTruthy();');
    expect(text).toContain('expect(other(input("x.json"))).toBeNull();');
    expect(text).not.toContain("kill");
  });

  it("names identifiers and fixtures", () => {
    expect(identifier("lab-west")).toBe("lab_west");
    expect(identifier("2nd")).toBe("_2nd");
    expect(fixtureName("hl7", day)).toBe("tried-2026-12-15.hl7");
    expect(fixtureName("fixed", day)).toBe("tried-2026-12-15.txt");
  });
});
