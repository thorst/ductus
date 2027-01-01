// An operator acting through the UI against the demo engine (scripts/demo-ui.sh): correcting a
// quarantined message, resending from the quarantine screen, pausing and resuming a destination
// and a link interface's senders, pausing one key, previewing a period resend, confirming a shorter retention, connection checks, draining; and an admin managing tokens.
// Runs after ui.spec.ts (playwright.config.ts), whose counts these change.

import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";

const token = process.env.DUCTUS_OPERATOR_TOKEN ?? "";
// The operator token's name: what the history shows as who did it, so a test can tell this
// run's entries from earlier runs' on a database that keeps them.
const operator = process.env.DUCTUS_OPERATOR_NAME ?? "";
const admin = process.env.DUCTUS_ADMIN_TOKEN ?? "";

async function signIn(page: Page, path: string, as = token) {
  await page.goto(path);
  await page.getByRole("button", { name: "Use an API token instead" }).click();
  await page.getByLabel("Token").fill(as);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).not.toHaveURL(/\/sign-in/); // the sign-in page has an h1 too
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}

const quarantined = (page: Page) => page.getByRole("table", { name: "Quarantined deliveries" }).locator("tbody tr");

test("an operator corrects a quarantined message: a copy goes, the original is replaced", async ({ page }) => {
  await signIn(page, "/quarantine");
  await expect(quarantined(page)).toHaveCount(4);
  await quarantined(page).first().getByRole("link").click();
  await expect(page.getByRole("heading", { level: 1 })).toContainText("quarantined");
  const original = page.url();

  await page.getByRole("button", { name: "Edit and resend" }).click();
  const dialog = page.getByRole("dialog", { name: /Edit and resend/ });
  await expect(dialog.getByLabel("archive (quarantined)")).toBeChecked();
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  const editor = dialog.getByLabel(/Message/);
  await editor.fill((await editor.inputValue()).replace("100003^^^MRN", "100004^^^MRN"));
  await dialog.getByLabel(/Reason/).fill("patient merged into 100004");
  await dialog.getByRole("button", { name: "Queue the copy" }).click();

  // The copy: its own page, linked to the original, sent (the code accepts patient 100004).
  await expect(page.getByRole("note")).toContainText("An edited copy of message");
  await expect(page.getByRole("heading", { level: 1 })).toContainText("sent");
  // Decided by the code the demo engine runs: its version, and the start that deployed it.
  const decided = page.getByRole("region", { name: "Destinations" });
  await expect(decided).toContainText(/[0-9a-f]{12}\s*deployed .* by /);
  await page.getByRole("button", { name: "Raw" }).click();
  await expect(page.locator("pre")).toContainText("PID|1||100004^^^MRN");

  // The original: as received, its delivery replaced, and the edit in its history.
  await page.goto(original);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("filtered");
  await expect(page.getByRole("region", { name: "Destinations" })).toContainText("replaced by edited copy");
  // A person decided that: no code version on the delivery; the history keeps the one before.
  await expect(page.getByRole("region", { name: "Destinations" })).toContainText("not recorded");
  const history = page.getByRole("region", { name: "History" });
  await expect(history).toContainText("Edited: copy");
  await expect(history).toContainText(/decided by [0-9a-f]{12}/);
  await expect(history).toContainText("patient merged into 100004");
  await page.screenshot({ path: "test-results/message-edited.png", fullPage: true });
});

test("resending from the quarantine screen", async ({ page }) => {
  await signIn(page, "/quarantine");
  await expect(quarantined(page)).toHaveCount(3);
  await quarantined(page).first().getByRole("checkbox").check();
  await page.getByRole("button", { name: "Resend 1 selected" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resend" }).click();
  await expect(page.getByRole("status")).toContainText("Resent 1 delivery.");
  // The code still rejects patient 100003: quarantined again, with the resend in its history.
  await expect(quarantined(page)).toHaveCount(3);
  await quarantined(page).first().getByRole("link").click();
  await expect(page.getByRole("region", { name: "History" })).toContainText("Resent");

  await page.goto("/quarantine");
  await page.getByLabel("Select all listed").check();
  await page.getByRole("button", { name: "Resend 3 selected" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resend" }).click();
  await expect(page.getByRole("status")).toContainText("Resent 3 deliveries.");
  await page.screenshot({ path: "test-results/quarantine.png", fullPage: true });
});

test("pausing a destination, then giving the reason, then resuming it", async ({ page }) => {
  await signIn(page, "/interfaces/adt");
  const archive = page.getByRole("region", { name: "archive" });
  await archive.getByRole("button", { name: "Pause archive" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Pause" }).click();
  await expect(archive).toContainText("Paused");
  await expect(archive).toContainText("no reason yet");

  await archive.getByRole("button", { name: "Add the reason" }).click();
  await page
    .getByRole("dialog")
    .getByLabel(/Reason/)
    .fill("archive disk being replaced");
  await page.getByRole("dialog").getByRole("button", { name: "Save the reason" }).click();
  await expect(archive).toContainText("archive disk being replaced");

  await archive.getByRole("button", { name: "Resume archive" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(archive.getByRole("button", { name: "Pause archive" })).toBeVisible();
  await expect(archive).not.toContainText("Paused");
});

test("pausing one patient for a destination, then resuming it", async ({ page }) => {
  await signIn(page, "/interfaces/adt");
  const archive = page.getByRole("region", { name: "archive" });
  await archive.getByRole("button", { name: "Pause a key of archive" }).click();
  const dialog = page.getByRole("dialog", { name: "Pause a key of archive" });
  await expect(dialog.getByRole("button", { name: "Pause the key" })).toBeDisabled();
  await dialog.getByLabel(/Key/).fill("100099");
  await dialog.getByLabel(/Reason/).fill("merging MRN 100099");
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  await dialog.getByRole("button", { name: "Pause the key" }).click();

  const keys = archive.getByRole("region", { name: "Paused keys" });
  await expect(keys).toContainText("1 key paused: the other keys go on");
  await expect(keys).toContainText("100099: holding 0");
  await expect(keys).toContainText("merging MRN 100099");
  await page.screenshot({ path: "test-results/key-paused.png", fullPage: true });

  await keys.getByRole("button", { name: "Resume key 100099" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(keys).toBeHidden();
  // The history says a key was paused, not which: keys are usually patient identifiers.
  const history = page.getByRole("tab", { name: "History" });
  await history.click();
  await expect(page.getByText("paused a key for adt/archive").first()).toBeVisible();
  await expect(page.getByText("100099")).toHaveCount(0);
});

// Preview only: sending would change the counts the later tests read (demo-resend.sh sends).
test("previewing a period resend to one destination", async ({ page }) => {
  await signIn(page, "/interfaces/adt");
  const archive = page.getByRole("region", { name: "archive" });
  await archive.getByRole("button", { name: "Resend a period to archive" }).click();
  const dialog = page.getByRole("dialog", { name: "Resend a period to archive" });
  await expect(dialog.getByLabel("Received in")).toHaveValue("24");
  await expect(dialog.getByRole("button", { name: "Resend", exact: true })).toBeDisabled();
  await dialog.getByLabel(/Everything, sent too/).check();
  await dialog.getByRole("button", { name: "Preview" }).click();
  await expect(dialog.getByRole("status")).toContainText(/[\d,]+ messages: .*sent/);
  await expect(dialog.getByRole("button", { name: /^Resend [\d,]+ messages$/ })).toBeEnabled();
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  await page.screenshot({ path: "test-results/resend-period.png", fullPage: true });
  // A change asks for a new Preview: what is sent is what was shown.
  await dialog.getByLabel("What it quarantined").check();
  await expect(dialog.getByRole("status")).toBeHidden();
  await expect(dialog.getByRole("button", { name: "Resend", exact: true })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
});

test("pausing a link interface's senders for planned work, then resuming them", async ({ page }) => {
  await signIn(page, "/interfaces/site-a-in");
  const links = page.getByRole("region", { name: "Links" });
  await expect(links).toContainText("Before planned work here, pause its links");
  await links.getByRole("button", { name: "Pause links" }).click();
  const dialog = page.getByRole("dialog", { name: "Pause site-a-in's links" });
  await expect(dialog.getByLabel("For")).toHaveValue("2");
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  await dialog.getByRole("button", { name: "Pause links" }).click();
  await expect(links).toContainText("Links paused by");
  await expect(links).toContainText("until");
  await expect(links).toContainText("(no reason yet)");

  // The reason later: the sending engines show it on their destination's page.
  await links.getByRole("button", { name: "Add the reason" }).click();
  await page
    .getByRole("dialog")
    .getByLabel(/Reason/)
    .fill("lab system upgrade");
  await page.getByRole("dialog").getByRole("button", { name: "Save the reason" }).click();
  await expect(links).toContainText(": lab system upgrade");
  await page.screenshot({ path: "test-results/link-paused.png", fullPage: true });

  await links.getByRole("button", { name: "Resume links" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume links" }).click();
  await expect(links.getByRole("button", { name: "Pause links" })).toBeVisible();
  await expect(links).not.toContainText("Links paused");

  // Each step in the interface's history, once: the pause with its end, the reason, the resume
  // (this run's: the demo database keeps earlier runs' too).
  await page.getByRole("tab", { name: "History" }).click();
  const ours = page.getByRole("listitem").filter({ hasText: operator });
  await expect(ours.filter({ hasText: /paused site-a-in's links until \d{4}-/ })).toHaveCount(1);
  await expect(ours.filter({ hasText: "paused site-a-in's links: lab system upgrade" })).toHaveCount(1);
  await expect(ours.filter({ hasText: "resumed site-a-in's links" })).toHaveCount(1);
});

test("an interface's console level for a while, then ended", async ({ page }) => {
  await signIn(page, "/interfaces/orders");
  await page.getByRole("button", { name: "Change for a while" }).click();
  const dialog = page.getByRole("dialog", { name: "orders's console level for a while" });
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  await dialog.getByLabel("Level").selectOption("info");
  await dialog.getByLabel(/Reason/).fill("INC0042");
  await dialog.getByRole("button", { name: "Change the level" }).click();
  const on = page.getByRole("region", { name: "Console level" });
  await expect(on).toContainText("Console level info until");
  await expect(on).toContainText("INC0042");
  await on.getByRole("button", { name: "End now" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "End now" }).click();
  await expect(on).toHaveCount(0);
});

test("confirming a shorter retention: the interface's name is typed first", async ({ page }) => {
  await signIn(page, "/retention");
  const rows = page.getByRole("table", { name: "Retention by interface" });
  await rows.getByRole("button", { name: "Confirm billing's shorter retention" }).click();
  const dialog = page.getByRole("dialog", { name: "Shorten billing's retention to 7 days" });
  await expect(dialog).toContainText("can't be undone");
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  const confirm = dialog.getByRole("button", { name: "Delete and shorten" });
  await expect(confirm).toBeDisabled();
  await dialog.getByLabel(/Type billing to confirm/).fill("billin");
  await expect(confirm).toBeDisabled();
  await dialog.getByLabel(/Type billing to confirm/).fill("billing");
  await confirm.click();
  // Applied: new messages keep 1 week; the older ones move as the change runs (billing's wait
  // for their paused destination, so the change stays in progress).
  const billing = rows.getByRole("row", { name: /billing/ });
  await expect(billing).toContainText("1w (7 days)");
  await expect(billing).toContainText("Changing from 49 to 7 days");
  // orders' archive windows (1.3.3) still wait: their own confirmation, the same way.
  await rows.getByRole("button", { name: "Confirm orders's shorter archive windows" }).click();
  const windows = page.getByRole("dialog", { name: "Shorten orders's archive windows" });
  await expect(windows).toContainText(
    "Its archive then keeps payloads 1y, index 7y (now payloads forever, index forever)",
  );
  await windows.getByLabel(/Type orders to confirm/).fill("orders");
  await windows.getByRole("button", { name: "Delete and shorten" }).click();
  await expect(rows.getByRole("row", { name: /orders/ })).toContainText("kept: payloads 1y, index 7y");
  await expect(rows.getByRole("button", { name: /Confirm/ })).toHaveCount(0);
  // orders archives (1.3.1): the Archive column says how much, and the others have none.
  await expect(rows.getByRole("columnheader", { name: "Archive" })).toBeVisible();
  await expect(rows.getByRole("row", { name: /orders/ })).toContainText(/\d+ messages, /);
  await expect(billing.getByRole("cell").nth(4)).toHaveText("–"); // Interface, Keeps, Configured, Change, Archive
});

test("the database page: a score, findings with their statements, the engine's own tables", async ({ page }) => {
  await signIn(page, "/database");
  await expect(page.getByRole("heading", { level: 1, name: "Database" })).toBeVisible();
  await expect(page.getByLabel(/^Score \d+ of 100$/)).toBeVisible();
  await expect(page.getByRole("heading", { name: "Findings" })).toBeVisible();
  const tables = page.getByRole("table", { name: "The largest tables" });
  await expect(tables.getByRole("row", { name: /messages_t\d+_\d{8}/ }).first()).toBeVisible();
  const indexes = page.getByRole("table", { name: "The largest indexes" });
  await expect(indexes.getByRole("row", { name: /messages_pending/ })).toContainText("ok");
});

test("the storage page: what each interface stored today, by type, and the hot store", async ({ page }) => {
  await signIn(page, "/storage");
  await expect(page.getByRole("heading", { level: 1, name: "Storage" })).toBeVisible();
  // The demo sent ADT to orders as it started: counted as stored, by type (1.3.5).
  const table = page.getByRole("table", { name: "Storage by interface" });
  await expect(table.getByRole("row", { name: /^orders/ })).toBeVisible();
  await expect(table.getByRole("row", { name: /ADT\^A0/ }).first()).toBeVisible();
  await expect(page.getByRole("region", { name: "Hot store" })).toContainText("on disk");
  await page.goto("/retention");
  await expect(page.getByRole("region", { name: "Upcoming" })).toContainText(
    /Messages counted since \d{4}-\d{2}-\d{2}/,
  );
});

test("the overview says what the lookup cache spares, and an operator empties it", async ({ page }) => {
  await signIn(page, "/");
  const row = page.getByRole("row").filter({ hasText: "fetch" });
  await expect(page.getByRole("columnheader", { name: "From the cache" })).toBeVisible();
  // One question, asked by every message: one call, the rest kept.
  await expect(row.getByRole("cell").nth(2)).toHaveText("1");
  await expect(row.getByRole("cell").nth(6)).not.toHaveText("0");
  await expect(page.getByText(/keeps 1 answer,/)).toBeVisible();
  await page.getByRole("button", { name: "Empty the lookup cache" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Empty it" }).click();
  await expect(page.getByText(/keeps 0 answers,/)).toBeVisible();
});

test("an operator finds what settings and code say, a group at a time", async ({ page }) => {
  await signIn(page, "/find?q=host");
  const settings = page.getByRole("region", { name: "Settings" });
  await expect(settings).toContainText("resources.yaml:");
  await expect(page.getByRole("status")).not.toContainText("operator");
  await settings.getByRole("button", { name: /Show all/ }).click();
  await expect(page).toHaveURL(/group=setting/);
  await expect(settings).toContainText("interfaces/adt/interface.yaml:");
  expect(await settings.getByRole("listitem").count()).toBeGreaterThan(5);
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  await page.screenshot({ path: "test-results/find-settings.png", fullPage: true });
  await page.getByRole("button", { name: "Back to everything found" }).click();
  await expect(page).not.toHaveURL(/group=/);
});

test("running the connection checks and saving the report", async ({ page }) => {
  await signIn(page, "/connections");
  await page.getByLabel("Wait per step").selectOption("2000");
  await page.getByRole("button", { name: "Run the checks" }).click();
  const report = page.getByRole("region", { name: "Report" });
  await expect(report.getByRole("status")).toContainText(/\d+ ok, \d+ warnings?, [1-9]\d* failed/, { timeout: 20_000 });
  // Nobody listens for adt's lab: its check fails, with what to do (failures are listed first).
  const lab = report.getByRole("table", { name: "Checks" }).locator("tbody tr").filter({ hasText: "127.0.0.1:6799" });
  await expect(lab).toContainText("Failed");
  await expect(report.getByRole("table", { name: "Checks" }).locator("tbody tr").first()).toContainText("Failed");
  // Orders' TLS listener, as its senders meet it (over loopback): the chain it serves, and what
  // doctor can't know.
  const orders = report.getByRole("table", { name: "Checks" }).locator("tbody tr").filter({ hasText: "0.0.0.0:6722" });
  await expect(orders).toContainText("MLLP over TLS");
  await expect(orders).toContainText("serves `orders-tls`");
  await expect(orders).toContainText("self-signed: senders must trust this very certificate");
  await expect(orders).toContainText("can't know the name senders connect with");
  await page.screenshot({ path: "test-results/connections.png", fullPage: true });
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    report.getByRole("button", { name: "Save the report" }).click(),
  ]);
  const saved = JSON.parse(readFileSync((await download.path())!, "utf8")) as { checks: unknown[] };
  expect(saved.checks.length).toBeGreaterThan(1);
});

test("draining, asking it to stop when drained, then taking messages again", async ({ page }) => {
  await signIn(page, "/drain");
  await page.getByRole("button", { name: "Start draining" }).click();
  const start = page.getByRole("dialog", { name: "Start draining" });
  await expect(start.getByLabel(/Stop the engine when drained/)).not.toBeChecked();
  await start.getByRole("button", { name: "Drain", exact: true }).click();
  // adt's lab is down, so the drain can't finish: it says what it waits for.
  const state = page.getByRole("region", { name: "Drain state" });
  await expect(state.getByRole("status")).toContainText("Draining");
  await expect(state).toContainText("Still delivering for: adt");
  await expect(page.getByRole("banner")).toContainText("Draining");
  // The header's badge and the page only look like this during a drain: axe them now.
  for (const t of ["light", "dark", "contrast"]) {
    await page.evaluate((theme) => localStorage.setItem("ductus.theme", theme), t);
    await page.reload();
    await expect(state.getByRole("status")).toContainText("Draining");
    const tags = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", ...(t === "contrast" ? ["wcag2aaa"] : [])];
    const { violations } = await new AxeBuilder({ page }).withTags(tags).analyze();
    expect(
      violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`),
      t,
    ).toEqual([]);
  }
  await page.evaluate(() => localStorage.removeItem("ductus.theme"));
  await page.reload();

  await state.getByRole("button", { name: "Stop when drained" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop when drained" }).click();
  await expect(state.getByRole("status")).toContainText("The engine stops once drained.");
  await page.screenshot({ path: "test-results/drain.png", fullPage: true });

  await state.getByRole("button", { name: "Take messages again" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Take messages" }).click();
  await expect(state.getByRole("status")).toContainText("Taking messages.");
  await expect(page.getByRole("banner")).not.toContainText("Draining");
});

test("an admin creates a token (its secret works, shown once), then revokes it", async ({ page, request }) => {
  await signIn(page, "/", admin);
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Tokens" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tokens");
  for (const t of ["light", "dark", "contrast"]) {
    await page.evaluate((theme) => localStorage.setItem("ductus.theme", theme), t);
    await page.reload();
    await expect(page.getByRole("table", { name: "Tokens" })).toBeVisible();
    const tags = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", ...(t === "contrast" ? ["wcag2aaa"] : [])];
    const { violations } = await new AxeBuilder({ page }).withTags(tags).analyze();
    expect(
      violations.map((v) => v.id),
      `${t} theme`,
    ).toEqual([]);
  }

  const name = `e2e-script-${Date.now()}`;
  await page.getByRole("button", { name: "New token" }).click();
  const create = page.getByRole("dialog", { name: "New token" });
  await create.getByLabel("Name").fill(name);
  await create.getByLabel(/^operator/).check();
  await create.getByRole("button", { name: "Create" }).click();

  const shown = page.getByRole("dialog", { name: `${name} (operator)` });
  await expect(shown).toContainText("shown only this once");
  const secret = await shown.getByLabel("Token").inputValue();
  expect(secret).toMatch(/^dux_[0-9a-f]{64}$/);
  const { violations } = await new AxeBuilder({ page }).include("[role=dialog]").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  const asScript = { headers: { Authorization: `Bearer ${secret}` } };
  const me = await request.get("/api/v1/session", asScript);
  expect(await me.json()).toMatchObject({ name, role: "operator" });
  await shown.getByRole("button", { name: "Done" }).click();

  const row = page.getByRole("table", { name: "Tokens" }).getByRole("row", { name: new RegExp(name) });
  await expect(row).toContainText("operator");
  await row.getByRole("button", { name: `Revoke ${name}` }).click();
  await page
    .getByRole("dialog", { name: `Revoke ${name}` })
    .getByRole("button", { name: "Revoke" })
    .click();
  await expect(row).toHaveCount(0);
  expect((await request.get("/api/v1/session", asScript)).status()).toBe(401);
});
