// Every page's first visit at a thousand interfaces and users (0.8.7.4), against the engine
// scripts/bench-pages.sh starts: how long until its heading is shown and nothing says "Loading…",
// then axe on the same pages in every theme. The times are printed, not asserted (a bench, not a
// test); accessibility violations fail.

import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";

const token = process.env.DUCTUS_ADMIN_TOKEN ?? "";
const VISITS = Number(process.env.VISITS ?? 5);

/** The pages that list interfaces, people or reports, and one interface's own page. */
const PAGES = [
  "/",
  "/interfaces",
  "/interfaces?mine=true",
  "/interfaces/v-0000",
  "/quarantine",
  "/hotspots",
  "/alerts",
  "/assets",
  "/owners",
  "/documentation",
  "/impact?vendor=Vendor%203",
  "/retention",
  "/connections",
  "/releases",
  "/users",
  "/tokens",
  "/account",
];

const AA_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"];

async function signIn(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Use an API token instead" }).click();
  await page.getByLabel("Token").fill(token);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).not.toHaveURL(/\/sign-in/);
}

/** A full load of `path` (the app and its data, nothing cached but the files) until it's shown. */
async function visit(page: Page, path: string): Promise<number> {
  const start = performance.now();
  await page.goto(path);
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible({ timeout: 60_000 });
  await expect(page.getByText("Loading…", { exact: true })).toHaveCount(0, { timeout: 60_000 });
  return performance.now() - start;
}

test("each page's first visit at a thousand interfaces and users", async ({ page }) => {
  test.setTimeout(600_000);
  await signIn(page);
  const rows: string[] = [];
  for (const path of PAGES) {
    const first = await visit(page, path);
    const again: number[] = [];
    for (let i = 1; i < VISITS; i++) again.push(await visit(page, path));
    again.sort((a, b) => a - b);
    const median = again[Math.floor((again.length - 1) / 2)] ?? first;
    rows.push(
      `   ${path.padEnd(28)} ${first.toFixed(0).padStart(6)} ms first, ${median.toFixed(0).padStart(6)} ms median of ${again.length} more`,
    );
  }
  console.log(`== first visits (to the heading, nothing loading)\n${rows.join("\n")}`);
});

test("the interface list pages through all of them", async ({ page }) => {
  await signIn(page);
  await page.goto("/interfaces?mine=false");
  const rows = page.locator("tbody tr");
  await expect(rows).toHaveCount(100);
  await expect(page.getByText("100 of 1,001 listed")).toBeVisible();
  await page.getByRole("button", { name: "Load more" }).click();
  await expect(rows).toHaveCount(200);
});

test("the paged pages have no accessibility violations in any theme", async ({ page }) => {
  test.setTimeout(600_000);
  await signIn(page);
  const found: string[] = [];
  for (const theme of ["light", "dark", "contrast"]) {
    await page.evaluate((t) => localStorage.setItem("ductus.theme", t), theme);
    const tags = theme === "contrast" ? [...AA_TAGS, "wcag2aaa"] : AA_TAGS;
    for (const path of PAGES) {
      await visit(page, path);
      const { violations } = await new AxeBuilder({ page }).withTags(tags).analyze();
      for (const v of violations)
        found.push(
          `${theme} ${path}: ${v.id}: ${v.nodes
            .map((n) => n.target.join(" "))
            .slice(0, 3)
            .join(", ")}`,
        );
    }
  }
  expect(found).toEqual([]);
});
