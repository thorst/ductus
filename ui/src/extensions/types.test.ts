import { Gauge } from "lucide-react";
import { describe, expect, it } from "vitest";
import { pages } from "@extensions";
import { withPages, type ExtensionPage } from "./types";

const page = (path: string, heading?: string): ExtensionPage => ({
  path,
  label: path,
  icon: Gauge,
  heading,
  component: () => null,
});

describe("a build's console pages", () => {
  const nav = [{ links: ["/"] }, { heading: "Engine", links: ["/retention", "/license"] }];

  it("go at the end of their section, or in a new one after the core's", () => {
    const placed = withPages(nav, [page("/usage", "Engine"), page("/day"), page("/odd", "Elsewhere")], (p) => p.path);
    expect(placed).toEqual([
      { links: ["/", "/day"] },
      { heading: "Engine", links: ["/retention", "/license", "/usage"] },
      { heading: "Elsewhere", links: ["/odd"] },
    ]);
    expect(nav[1]?.links).toEqual(["/retention", "/license"]);
  });

  it("are none in the community edition's UI", () => {
    expect(pages).toEqual([]);
    expect(withPages(nav, pages, (p) => p.path)).toEqual(nav);
  });
});
