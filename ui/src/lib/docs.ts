// The company-defined documentation fields (docs-schema.yaml): reading values the way the
// screens show and filter them. The engine has already said what's missing and what's wrong.

import type { Schemas } from "@/api/client";

export type DocsReport = Schemas["DocsReport"];
export type DocsField = Schemas["DocsField"];
export type DocsEntry = Schemas["DocsEntry"];

/** The filter value for "this field has no value". */
export const NO_VALUE = "__no_value__";

/** What a value says, as a list of texts: a text is one, a list is its items, nothing is none. */
export function texts(value: unknown): string[] {
  if (typeof value === "string") return value.trim() ? [value.trim()] : [];
  if (Array.isArray(value)) return value.flatMap(texts);
  return [];
}

/** The fields that apply at a level (an entry's `level`), in the order the file lists them. */
export const fieldsFor = (report: DocsReport, level: string) =>
  report.fields.filter((f) => f.applies_to.includes(level));

/** Per required field: how many of the entries it applies to lack it (the engine counts over all of them). */
export function missingCounts(fields: DocsField[]) {
  return fields.filter((f) => f.required).map((field) => ({ field, missing: field.missing, of: field.of }));
}

/** The entry for an interface, a destination (`interface.destination`) or a resource name. */
export const entryNamed = (report: DocsReport, level: string, name: string) =>
  report.entries.find((e) => e.level === level && e.name === name);

/** A date as the person who wrote it reads it; anything else as written. */
export function dateText(value: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!m) return value;
  const date = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])));
  return date.toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
}

/** Only http(s) addresses become links: the engine runs with values `ductus validate` would reject. */
export const isWebUrl = (text: string) => /^https?:\/\/[^\s/]/i.test(text);
