import type { Schemas } from "@/api/client";

/**
 * "Save as fixture" (1.1.5): a test for the interface's `.test.ts` that asserts what a try just
 * showed, each destination's function called on the fixture as `ductus test` calls it. HL7 output
 * is compared whole; other formats' outputs are checked to exist, with what was sent in a comment
 * (their serialization is the engine's, not the function's return value).
 */
export function fixtureTest(answer: Schemas["TryAnswer"], fixture: string, today = new Date()): string {
  const tried = answer.destinations.filter((d) => d.function);
  const date = today.toISOString().slice(0, 10);
  const alias = (d: Schemas["TriedInfo"]) => identifier(d.destination);
  const sdk = new Set(["expect", "input", "test"]);
  if (tried.some((d) => d.decision === "filtered" && d.reason)) sdk.add("kill");
  const lines: string[] = [];
  lines.push(`import { ${[...sdk].sort().join(", ")} } from "@ductus/sdk";`);
  for (const d of tried) {
    const f = d.function!;
    lines.push(`import { ${f.name} as ${alias(d)} } from "./${f.file}";`);
  }
  lines.push("");
  for (const d of tried) {
    const call = `${alias(d)}(input(${JSON.stringify(fixture)}))`;
    lines.push(`test(${JSON.stringify(`${d.destination}: ${fixture} as tried on ${date}`)}, () => {`);
    switch (d.decision) {
      case "sent":
        if (answer.format === "hl7") {
          lines.push(`  expect(String(${call})).toBe(${JSON.stringify(d.output ?? "")});`);
        } else {
          lines.push(`  // It sent: ${oneLine(d.output ?? "")}`);
          lines.push(`  expect(${call}).toBeTruthy();`);
        }
        break;
      case "filtered":
        lines.push(
          d.reason ? `  expect(${call}).toEqual(kill(${JSON.stringify(d.reason)}));` : `  expect(${call}).toBeNull();`,
        );
        break;
      case "quarantined":
        lines.push(`  expect(() => ${call}).toThrow(${JSON.stringify(d.reason ?? "")});`);
        break;
      default:
        lines.push(`  // Not decided by the try (${oneLine(d.reason ?? "")}): write what it should do.`);
    }
    lines.push("});", "");
  }
  return lines.join("\n");
}

/** A destination's name as a JavaScript identifier (`lab-west` → `lab_west`). */
export function identifier(name: string): string {
  const plain = name.replace(/[^A-Za-z0-9_$]/g, "_");
  return /^[0-9]/.test(plain) ? `_${plain}` : plain;
}

/** A fixture's file name for a format: `tried-<date>.hl7`. */
export function fixtureName(format: string, today = new Date()): string {
  const extension = { hl7: "hl7", json: "json", xml: "xml", x12: "x12", csv: "csv" }[format] ?? "txt";
  return `tried-${today.toISOString().slice(0, 10)}.${extension}`;
}

function oneLine(text: string): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > 160 ? `${flat.slice(0, 157)}…` : flat;
}
