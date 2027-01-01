// The web UI against a real engine (scripts/demo-ui.sh sets it up: adt's lab behind, orders
// quarantining patient 100003, billing paused).

import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";

const token = process.env.DUCTUS_VIEWER_TOKEN ?? "";

async function signIn(page: Page, path = "/") {
  await page.goto(path);
  await expect(page).toHaveURL(/\/sign-in/);
  await page.getByRole("button", { name: "Use an API token instead" }).click();
  await page.getByLabel("Token").fill(token);
  await page.getByRole("button", { name: "Sign in" }).click();
  // Signed in only once it's left this page: navigating sooner can cancel the sign-in request
  // (a CI run went to the next page while still signed out).
  await expect(page).not.toHaveURL(/\/sign-in/);
}

async function theme(page: Page, name: string) {
  await page.evaluate((t) => localStorage.setItem("ductus.theme", t), name);
  await page.reload();
}

/** The screens axe visits in every theme. */
const AXE_PAGES = [
  "/",
  "/interfaces",
  "/interfaces/adt",
  "/interfaces/adt?tab=flow",
  "/interfaces/orders?tab=try",
  "/interfaces/orders?tab=messages",
  "/interfaces/billing?tab=history",
  "/quarantine",
  "/hotspots",
  "/hotspots?interface=adt&destination=lab",
  "/search?control_id=3&interface=orders",
  "/impact?vendor=Epic%20Systems",
  "/assets",
  "/assets?kind=certificate&name=senders-ca",
  "/assets?kind=code&name=lib%2Fpatients.ts",
  "/find",
  "/find?q=orders",
  "/owners",
  "/documentation",
  "/documentation?field=baa_signed&value=__no_value__",
  "/interfaces/orders",
  "/retention",
  "/database",
  "/storage",
  "/drain",
  "/connections",
  "/tokens",
  "/users",
  "/license",
  "/account",
  "/api-reference",
  "/appearance",
];

const AA_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"];

async function axeClean(page: Page, label: string, tags: string[]) {
  for (const path of AXE_PAGES) {
    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    // The Appearance page's preview and samples draw the user's own colors, not the theme's, so
    // AAA (a promise of the High contrast theme) can't apply to them; they stay in the AA runs.
    const axe = new AxeBuilder({ page }).withTags(tags);
    if (tags.includes("wcag2aaa")) axe.exclude("[data-user-colors]");
    const { violations } = await axe.analyze();
    const found = violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
    expect(found, `${label}, ${path}`).toEqual([]);
  }
}

test("a wrong token is refused; the right one signs in and comes back to the page asked for", async ({
  page,
  context,
}) => {
  await page.goto("/interfaces/adt");
  await expect(page).toHaveURL(/\/sign-in\?redirect=/);
  await page.getByRole("button", { name: "Use an API token instead" }).click();
  await page.getByLabel("Token").fill("dux_wrong");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("unknown or revoked token");

  await page.getByLabel("Token").fill(token);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page).toHaveURL(/\/interfaces\/adt$/);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("adt");

  // The session is a cookie page scripts can't read; the token isn't kept anywhere.
  const cookie = (await context.cookies()).find((c) => c.name === "__Host-ductus_session");
  expect(cookie).toMatchObject({ httpOnly: true, secure: true, sameSite: "Strict", path: "/" });
  expect(await page.evaluate(() => document.cookie)).not.toContain("ductus_session");
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("dux_");
});

test("the overview says what needs attention", async ({ page }) => {
  await signIn(page);
  const attention = page.getByRole("region", { name: "Needs attention" });
  await expect(attention.getByRole("listitem").filter({ hasText: "adt → lab" })).toContainText("Behind");
  await expect(attention.getByRole("listitem").filter({ hasText: "orders" })).toContainText("Errors");
  await expect(attention.getByRole("listitem").filter({ hasText: "billing" })).toContainText("Paused");
  // Every destination by its name, the only one too (no `default` left out).
  await expect(attention.getByRole("listitem").filter({ hasText: "billing → invoices" })).toContainText("Paused");
  const tile = (label: string) =>
    page.getByRole("term").filter({ hasText: label }).locator("xpath=following-sibling::dd[1]");
  await expect(tile("Quarantined")).toHaveText("4");
  await expect(tile("Interfaces")).toHaveText("4");
  await expect(page.getByText("Live", { exact: true })).toBeVisible();
  for (const t of ["light", "dark", "contrast"]) {
    await theme(page, t);
    await expect(attention).toBeVisible();
    await page.screenshot({ path: `test-results/overview-${t}.png`, fullPage: true });
  }
});

test("interfaces can be filtered", async ({ page }) => {
  await signIn(page, "/interfaces");
  const rows = page.locator("tbody tr");
  await expect(rows).toHaveCount(4);
  await page.getByLabel("Filter interfaces").fill("orders team");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("orders");
  await page.getByLabel("Filter interfaces").fill("");
  await page.getByLabel("Only those needing attention").check();
  await expect(rows).toHaveCount(2);
  await expect(page.locator("tbody")).not.toContainText("billing");
  await rows.filter({ hasText: "adt" }).click();
  await expect(page).toHaveURL(/\/interfaces\/adt$/);
});

test("a destination's state, its last error and a pause with its reason", async ({ page }) => {
  await signIn(page, "/interfaces/adt");
  const lab = page.getByRole("region", { name: "lab", exact: true });
  await expect(lab).toContainText("Behind");
  await expect(lab).toContainText("Last error");
  await expect(page.getByRole("region", { name: "archive" })).toContainText("OK");
  await expect(page.getByText("Epic (Epic Systems)")).toBeVisible();
  // The heap of the pool thread its code runs on.
  await expect(page.getByText(/^pool-\d+: [\d.]+ [KM]B of [\d.]+ MB/)).toBeVisible();
  await page.screenshot({ path: "test-results/interface-adt.png", fullPage: true });

  await page.goto("/interfaces/billing");
  await expect(page.getByText("invoice system upgrade tonight")).toBeVisible();
});

test("an interface's flow: what each destination did, and where the time goes", async ({ page }) => {
  await signIn(page, "/interfaces/adt");
  await page.getByRole("tab", { name: "Flow" }).click();
  await expect(page).toHaveURL(/tab=flow/);
  await expect(page.getByRole("tabpanel", { name: "Flow" })).toContainText(/Received [\d,]+ since the engine started/);
  const destinations = page.getByRole("region", { name: "Destinations" });
  const archive = destinations.getByRole("row").filter({ has: page.getByRole("rowheader", { name: "archive" }) });
  // The bar says every stage it shows, at the chosen quantile, for screen readers too.
  await expect(archive.getByRole("img")).toHaveAccessibleName(/^archive at p95: Receive [\d.]+ ms, Wait /);
  await page.getByRole("radio", { name: "p99" }).click();
  await expect(destinations.getByRole("columnheader", { name: "Where the time goes (p99)" })).toBeVisible();
  await expect(archive.getByRole("img")).toHaveAccessibleName(/^archive at p99: /);
  await page.screenshot({ path: "test-results/interface-flow.png", fullPage: true });
});

test("the Try tab runs a fixture through the code, sending nothing, and keeps it as a test", async ({ page }) => {
  await signIn(page, "/interfaces/orders");
  await page.getByRole("tab", { name: "Try" }).click();
  await expect(page).toHaveURL(/tab=try/);
  await page.getByLabel("Start from a fixture").selectOption("unknown-patient.hl7");
  const message = page.getByRole("textbox", { name: /^Message/ });
  await expect(message).toHaveValue(/PID\|1\|\|100003/);
  await page.getByRole("button", { name: "Run" }).click();
  const answer = page.getByRole("region", { name: "What it would do" });
  await expect(answer.getByLabel("archive: Quarantined")).toContainText("unknown patient 100003 in the order system");
  await expect(answer).toContainText("Nothing was sent.");

  // Another patient: sent, and kept as a fixture with a test expecting that.
  await message.fill((await message.inputValue()).replace("100003", "100001"));
  await page.getByRole("button", { name: "Run" }).click();
  await expect(answer.getByLabel("archive: Sent")).toContainText("PID|1||100001^^^MRN||DOE^JANE");
  const download = page.waitForEvent("download");
  await answer.getByRole("button", { name: "Save as fixture" }).click();
  expect((await download).suggestedFilename()).toMatch(/^tried-\d{4}-\d{2}-\d{2}\.hl7$/);
  await expect(answer.getByLabel("The test")).toContainText('import { transform as archive } from "./transform.ts";');
  await expect(answer.getByLabel("The test")).toContainText("expect(String(archive(input(");
  await page.screenshot({ path: "test-results/interface-try.png", fullPage: true });
});

test("an interface's history: who changed it, what and why", async ({ page }) => {
  await signIn(page, "/interfaces/billing");
  await page.getByRole("tab", { name: "History" }).click();
  await expect(page).toHaveURL(/tab=history/);
  const history = page.getByRole("region", { name: "History" });
  // The demo paused billing after its start: the newest change, with who and why.
  const newest = history.getByRole("listitem").first();
  await expect(newest).toContainText("Audit log");
  await expect(newest).toContainText("paused billing");
  await expect(newest).toContainText("invoice system upgrade tonight");
  await expect(newest).toContainText("Touches: invoices");
  // One part at a time: the pause is its destination's, not the source's.
  const show = page.getByRole("combobox", { name: "Show" });
  await show.selectOption({ label: "Destination invoices" });
  await expect(history.getByRole("listitem").first()).toContainText("paused billing");
  await show.selectOption({ label: "Source" });
  await expect(history.or(page.getByText("Nothing recorded yet.")).first()).toBeVisible();
  await expect(history.getByRole("listitem").filter({ hasText: "paused billing" })).toHaveCount(0);
  await show.selectOption({ label: "Whole interface" });
  // The demo's project isn't in git: said, not hidden.
  await expect(page.getByText("the project isn't in a git repository: no commits")).toBeVisible();
  // Everything: this run's start too, changed or not.
  await page.getByLabel(/Everything/).check();
  await expect(history.getByRole("listitem").filter({ hasText: "Deployed" }).first()).toBeVisible();
  await page.screenshot({ path: "test-results/interface-history.png", fullPage: true });
});

test("a quarantined message: why, what each destination did, and its HL7 fields", async ({ page }) => {
  await signIn(page, "/interfaces/orders?tab=messages");
  await page.getByRole("button", { name: "quarantined" }).click();
  await expect(page).toHaveURL(/status=quarantined/);
  const rows = page.getByRole("table", { name: "orders messages" }).getByRole("row");
  await expect(rows).toHaveCount(5); // header + 4
  await rows.nth(1).getByRole("link").click();

  await expect(page.getByRole("heading", { level: 1 })).toContainText("quarantined");
  await expect(page.getByText("unknown patient 100003 in the order system").first()).toBeVisible();
  await page.locator("[data-path='PID-3.1']").hover();
  await expect(page.getByText("PID-3.1", { exact: true })).toBeVisible();
  await page.screenshot({ path: "test-results/message.png", fullPage: true });
  await page.getByRole("button", { name: "Raw" }).click();
  await expect(page.locator("pre")).toContainText("PID|1||100003^^^MRN");
  // Whoever may read the payload may debug it in VS Code: the link names this engine, the
  // interface and the message (the extension's handler reads exactly these).
  const id = /\/messages\/(\d+)/.exec(page.url())?.[1] ?? "";
  const origin = new URL(page.url()).origin;
  await expect(page.getByRole("link", { name: "Debug in VS Code" })).toHaveAttribute(
    "href",
    `vscode://getductus.ductus/debug-message?${new URLSearchParams({ engine: origin, interface: "orders", message: id })}`,
  );
  // A viewer looks; acting is for operators.
  await expect(page.getByRole("button", { name: "Edit and resend" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Resend/ })).toHaveCount(0);
});

test("the quarantine across interfaces", async ({ page }) => {
  await signIn(page, "/quarantine");
  const rows = page.getByRole("table", { name: "Quarantined deliveries" }).locator("tbody tr");
  await expect(rows).toHaveCount(4);
  await expect(rows.first()).toContainText("unknown patient 100003");
  await expect(page.getByRole("link", { name: /Quarantine\s*4/ }).first()).toBeVisible();
  // The filter offers the interfaces with something quarantined.
  await page.getByLabel("Interface").selectOption("orders");
  await expect(page).toHaveURL(/interface=orders/);
  await expect(rows).toHaveCount(4);
  await page.goto("/quarantine?interface=adt");
  await expect(page.getByText("Nothing quarantined in adt.")).toBeVisible();
  await expect(page.getByRole("button", { name: /Resend/ })).toHaveCount(0); // a viewer
});

test("a behind destination links to where its messages are stuck", async ({ page }) => {
  await signIn(page, "/interfaces/adt");
  await expect(page.getByRole("region", { name: "archive" }).getByRole("link", { name: /stuck/ })).toHaveCount(0);
  await page.getByRole("region", { name: "lab", exact: true }).getByRole("link", { name: "Where it's stuck" }).click();
  await expect(page).toHaveURL(/\/hotspots\?interface=adt&destination=lab$/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Hotspots: adt → lab");
  // Above the backlog, where the interface's latest messages went (1.2.7): by lane, and its busiest keys.
  const traffic = page.getByRole("region", { name: "Traffic: adt" });
  await expect(traffic).toContainText(/[\d,]+ messages? .*over \d+ of \d+ lanes/);
  await expect(traffic.getByRole("list", { name: "Messages per lane" }).getByRole("listitem").first()).toBeVisible();
  await expect(traffic.getByRole("table", { name: "Busiest keys" }).locator("tbody tr").first()).toBeVisible();
  const lab = page.getByRole("region", { name: "adt → lab" });
  await expect(lab).toContainText(/\d+ waiting in \d+ of \d+ lanes/);
  const lanes = lab.getByRole("table", { name: "Lanes waiting for lab" }).locator("tbody tr");
  await expect(lanes.first()).toBeVisible();
  // One lane's first message is the one the worker keeps retrying; the others wait behind it.
  const blocked = lanes.filter({ hasText: /refused/i });
  await expect(blocked).toHaveCount(1);
  await expect(lanes.first()).toContainText(/refused/i); // listed first
  await expect(lab).toContainText(/blocked by message \d+/);
  await page.screenshot({ path: "test-results/hotspots.png", fullPage: true });
  await blocked.getByRole("link").click();
  await expect(page.getByRole("heading", { level: 1 })).toContainText("pending");
});

test("which interfaces a vendor touches, and the names known when none", async ({ page }) => {
  await signIn(page, "/impact");
  await page.getByLabel("Look for").selectOption("vendor");
  // (A label wrapping a select includes its options' text: "Look for" holds "Vendor" too.)
  const vendor = page.getByRole("textbox", { name: "Vendor" });
  await vendor.fill("epic systems");
  await page.getByRole("button", { name: "Find" }).click();
  await expect(page).toHaveURL(/vendor=epic/);
  await expect(page.getByRole("status")).toContainText("1 of 4 interfaces touch");
  const hits = page.getByRole("table", { name: "Affected interfaces" }).locator("tbody tr");
  await expect(hits.first()).toContainText("adt");
  await expect(hits.first()).toContainText("ADT team");

  await vendor.fill("Nobody Inc");
  await page.getByRole("button", { name: "Find" }).click();
  await expect(page.getByRole("status")).toContainText("No interface touches");
  await page.getByRole("button", { name: "Epic Systems" }).click();
  await expect(hits.first()).toContainText("adt");
});

test("what interfaces share, what uses it, and what nothing does", async ({ page }) => {
  await signIn(page, "/assets");
  const rows = page.getByRole("table", { name: "Assets" }).locator("tbody tr");
  await expect(rows).toHaveCount(12);
  const pair = rows.filter({ hasText: "orders-tls" });
  await expect(pair).toContainText("Orders team");
  await expect(pair).toContainText("Certificate");
  // ductus.yaml uses these, though no interface does: not unused.
  await expect(rows.filter({ hasText: "corp-directory" })).toContainText("only the engine");
  await expect(rows.filter({ hasText: "corp-directory" })).not.toContainText("unused");

  // The filters are in the URL, so a link keeps them.
  await page.getByLabel("Only those nothing uses").check();
  await expect(page).toHaveURL(/unused=true/);
  await expect(rows).toHaveCount(7);
  await expect(rows.first()).toContainText("unused");
  await page.getByLabel("Only those nothing uses").uncheck();
  await page.getByLabel("Kind").selectOption("certificate");
  await expect(page).toHaveURL(/kind=certificate/);
  await expect(rows).toHaveCount(3);
  await page.getByLabel("Filter assets").fill("orders");
  await expect(rows).toHaveCount(1);
  await page.screenshot({ path: "test-results/assets.png", fullPage: true });

  // One asset: who uses it, how, and who to tell.
  await rows.getByRole("link", { name: "orders-tls" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("orders-tls");
  await expect(page.getByRole("region", { name: "Who to tell" })).toContainText("Orders team");
  const uses = page.getByRole("table", { name: "Interfaces it touches" }).locator("tbody tr");
  await expect(uses).toHaveCount(1);
  await expect(uses.first()).toContainText("orders");
  await page.screenshot({ path: "test-results/asset.png", fullPage: true });

  // A shared file: who uses each thing it exports, and what nothing does.
  await page.goto("/assets?kind=code");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("1 unused export");
  await rows.getByRole("link", { name: "lib/patients.ts" }).click();
  const exported = page.getByRole("table", { name: "Exports" }).locator("tbody tr");
  await expect(exported).toHaveCount(3);
  await expect(exported.nth(0)).toContainText("isKnown");
  await expect(exported.nth(0)).not.toContainText("boolean"); // how it's written is code: not a viewer's
  await expect(exported.nth(1)).toContainText("Deprecated: use isKnown");
  await expect(exported.nth(1)).toContainText("orders");
  await expect(exported.nth(2)).toContainText("unused");
  await expect(uses.first()).toContainText("imports it: isKnown, isUnknown");
  await page.screenshot({ path: "test-results/asset-code.png", fullPage: true });

  await page.goto("/assets?kind=api&name=pharmacy");
  await expect(page.getByRole("status")).toContainText("No interface uses it");
  await page.goto("/assets?kind=api&name=nobody");
  await expect(page.getByRole("alert")).toContainText("no api named `nobody`");
});

test("find: one box on every page, names for a viewer, each leading to its page", async ({ page }) => {
  await signIn(page);
  // From the header, by keyboard alone.
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("searchbox", { name: "Find anything" })).toBeFocused();
  await page.keyboard.type("orders");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/find\?q=orders/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Find");
  await expect(page.getByRole("region", { name: "Interfaces" }).getByRole("link", { name: "orders" })).toBeVisible();
  const assets = page.getByRole("region", { name: "Assets" });
  await expect(assets).toContainText("orders-tls");
  // What files say isn't a viewer's, and the page says so rather than finding less in silence.
  await expect(page.getByRole("status")).toContainText("takes an operator or an admin");
  await expect(page.getByRole("region", { name: "Settings" })).toHaveCount(0);
  await page.screenshot({ path: "test-results/find.png", fullPage: true });

  // As it's typed, in the URL too; Ctrl+K comes back to the page's own box.
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("searchbox", { name: "Find", exact: true })).toBeFocused();
  await page.keyboard.type("epic");
  await expect(page).toHaveURL(/q=epic/);
  await page.getByRole("region", { name: "Vendors" }).getByRole("link", { name: "Epic Systems" }).click();
  await expect(page).toHaveURL(/\/impact\?vendor=Epic/);
  await expect(page.getByRole("searchbox", { name: "Find anything" })).toHaveValue("");

  await page.goto("/find?q=finance");
  await page.getByRole("region", { name: "Owners" }).getByRole("link", { name: "Finance" }).click();
  await expect(page.getByLabel("Filter owners")).toHaveValue("Finance");

  await page.goto("/find?q=no-such-thing");
  await expect(page.getByRole("status")).toContainText("Nothing has “no-such-thing” in it");
  const refused = await page.request.get("/api/v1/find?q=orders&group=setting");
  expect(refused.status()).toBe(403);
});

test("moving an owner's interfaces is previewed as a patch for the repository", async ({ page }) => {
  await signIn(page, "/owners");
  const owners = page.getByRole("region", { name: "Owners", exact: true });
  for (const owner of ["ADT team", "Finance", "Orders team"]) await expect(owners).toContainText(owner);

  const move = page.getByRole("region", { name: "Move ownership" });
  await move.getByRole("combobox", { name: "From" }).fill("ADT team");
  await move.getByRole("combobox", { name: "To" }).fill("Integration team");
  await move.getByRole("button", { name: "Preview" }).click();
  const preview = page.getByRole("region", { name: "Preview" });
  await expect(preview).toContainText("1 owner value in 1 file would change. Nothing has been written.");
  await expect(preview).toContainText("interfaces/adt/interface.yaml");
  await expect(preview).toContainText("+   owner: Integration team");
  await expect(preview).toContainText("ductus owners reassign --from 'ADT team' --to 'Integration team'");
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    preview.getByRole("button", { name: "Download the patch" }).click(),
  ]);
  const patch = readFileSync((await download.path())!, "utf8");
  expect(patch).toContain("--- a/interfaces/adt/interface.yaml");
  expect(patch).toContain("\n+  owner: Integration team\n");
  await page.screenshot({ path: "test-results/owners.png", fullPage: true });
  // Nothing was written: the owners are as they were.
  await page.reload();
  await expect(owners).toContainText("ADT team");
});

test("search finds a message by its control id, in the hot store, and keeps the search in the URL", async ({
  page,
}) => {
  await signIn(page, "/search");
  const form = page.getByRole("form", { name: "Search messages" });
  await expect(form.getByRole("button", { name: "Search" })).toBeDisabled(); // nothing to search by yet
  // gen's message 3 is patient 100003's (patient = sequence mod 5), whom orders' code quarantines.
  // (By key it'd find nothing: orders sets no `ordering.key`, so its messages have none.)
  await form.getByLabel("Control id").fill("3");
  await form.getByLabel("Interface").fill("orders");
  await form.getByRole("button", { name: "Search" }).click();
  await expect(page).toHaveURL(/control_id=(%22)?3/); // the router quotes text that looks like a number
  const found = page.getByRole("table", { name: "Messages found" });
  const row = found.getByRole("row", { name: /orders/ });
  await expect(row).toContainText("quarantined");
  await expect(row).toContainText("Hot store");
  const { violations } = await new AxeBuilder({ page }).include("main").analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
  // By content (1.3.4b): a scan of the last 31 days, saying how far back it read. Patient 100003's
  // are gen's 3, 8, 13 and 18.
  await form.getByLabel("Control id").fill("");
  await form.getByLabel("Text (as received)").fill("100003^^^MRN");
  await form.getByRole("button", { name: "Search" }).click();
  await expect(page).toHaveURL(/text=100003/);
  await expect(found.getByRole("row", { name: /orders/ })).toHaveCount(4);
  await expect(page.getByRole("status").filter({ hasText: "Searched all back to" })).toBeVisible();
  const scanned = await new AxeBuilder({ page }).include("main").analyze();
  expect(scanned.violations.map((v) => v.id)).toEqual([]);
  // A hot message opens its page.
  await found
    .getByRole("row", { name: /orders/ })
    .first()
    .getByRole("link")
    .click();
  await expect(page).toHaveURL(/\/messages\/\d+/);
});

test("retention, the shorter window waiting, drain and connection checks, as a viewer", async ({ page }) => {
  await signIn(page, "/retention");
  const billing = page.getByRole("table", { name: "Retention by interface" }).getByRole("row", { name: /billing/ });
  await expect(billing).toContainText("7w (49 days)");
  await expect(billing).toContainText("Shorter (7 days) waits for a confirmation");
  await expect(page.getByRole("status")).toContainText(
    "2 interfaces have a shorter retention or archive windows waiting for a confirmation",
  );
  // orders' archive keeps everything; its windows (1.3.3) would delete sooner, so they wait too.
  const orders = page.getByRole("table", { name: "Retention by interface" }).getByRole("row", { name: /orders/ });
  await expect(orders).toContainText("payloads 1y, index 7y waits for a confirmation");
  await expect(page.getByRole("region", { name: "Held area" })).toContainText("Nothing held.");
  await expect(page.getByRole("button", { name: /Confirm/ })).toHaveCount(0); // a viewer

  await page.goto("/drain");
  await expect(page.getByRole("status")).toContainText("Taking messages.");
  await expect(page.getByRole("button", { name: "Start draining" })).toHaveCount(0);

  await page.goto("/connections");
  await expect(page.getByText("Running the checks needs an operator token.")).toBeVisible();

  // Tokens are an admin's: not in a viewer's navigation, and the page says why.
  await expect(page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Tokens" })).toHaveCount(0);
  await page.goto("/tokens");
  await expect(page.getByText("Managing tokens needs an admin token.")).toBeVisible();
});

// The demo runs the community edition (1.2.1): the page says there's nothing to license, offers no
// install, and no page carries a license banner.
test("the License page says which build this is", async ({ page }) => {
  await signIn(page, "/license");
  await expect(page.getByRole("heading", { level: 1, name: "License" })).toBeVisible();
  await expect(page.getByRole("region", { name: "This build" })).toContainText("community edition");
  await expect(page.getByRole("button", { name: "Install a license file" })).toHaveCount(0);
  await expect(page.getByRole("status", { name: "License" })).toHaveCount(0);
  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Overview" }).first().click();
  await expect(page.getByRole("status", { name: "License" })).toHaveCount(0);
  await expect(
    page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "License" }).first(),
  ).toBeVisible();
});

test("the API reference is in the binary and loads only when opened", async ({ page }) => {
  const chunks: string[] = [];
  page.on("request", (r) => {
    if (/\/assets\/api-reference-[^/]+\.js$/.test(r.url())) chunks.push(r.url());
  });
  await signIn(page);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Overview");
  expect(chunks, "a first visit doesn't load the reference").toEqual([]);

  await page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "API reference" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("API reference");
  expect(chunks).toHaveLength(1);
  // Every endpoint, in the engine's own words, with who may call it and a curl example.
  const health = page.getByRole("region", { name: "GET /health" });
  await expect(health).toContainText("no token");
  await expect(health).toContainText(`curl -s '${new URL(page.url()).origin}/api/v1/health'`);
  await page.getByLabel("Find an endpoint").fill("resend");
  const resend = page.getByRole("region", { name: "POST /messages/{id}/resend" });
  await expect(resend).toContainText("operator");
  await expect(resend).toContainText("-X POST");
  await expect(page.getByRole("region", { name: "GET /health" })).toHaveCount(0);
  await page.screenshot({ path: "test-results/api-reference.png", fullPage: true });
  await page.getByLabel("Find an endpoint").fill("");
  await page
    .getByRole("region", { name: "POST /messages/{id}/resend" })
    .getByRole("link", { name: "ResentMessage" })
    .click();
  await expect(page.getByRole("region", { name: "ResentMessage", exact: true })).toBeInViewport();
});

test("no accessibility violations in any theme", async ({ page }) => {
  test.setTimeout(240_000);
  await signIn(page);
  for (const t of ["light", "dark", "contrast"]) {
    await theme(page, t);
    // High contrast promises AAA (7:1); the others AA.
    await axeClean(page, `${t} theme`, [...AA_TAGS, ...(t === "contrast" ? ["wcag2aaa"] : [])]);
  }
});

/** The five colors on the Appearance page, by their hex boxes. */
async function setColors(page: Page, colors: Record<string, string>) {
  for (const [label, hex] of Object.entries(colors)) await page.getByLabel(`${label} as hex`).fill(hex);
}

const hardToRead = (page: Page) =>
  page.getByRole("table", { name: "Contrast of each pair of colors" }).getByText("Hard to read");

test("custom colors: a preset is worn everywhere, survives a reload, and passes axe", async ({ page }) => {
  test.setTimeout(300_000);
  await signIn(page, "/appearance");
  await expect(page.getByRole("status").first()).toContainText("Every pair reaches WCAG AA");
  for (const name of ["Sepia", "Ocean"]) {
    await page.getByLabel("Start from").selectOption(name);
    await expect(hardToRead(page)).toHaveCount(0);
    await page.getByRole("button", { name: "Use these colors" }).click();
    await expect(page.getByText("These colors are in use.")).toBeVisible();
    // The page itself wears them: its background is the preset's.
    const bg = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
    expect(bg).toBe(name === "Sepia" ? "rgb(244, 236, 216)" : "rgb(10, 31, 43)");
    await page.reload();
    expect(await page.evaluate(() => document.documentElement.dataset.theme)).toBe("custom");
    await axeClean(page, `custom ${name}`, AA_TAGS);
    await page.screenshot({ path: `test-results/appearance-${name.toLowerCase()}.png`, fullPage: true });
  }
  // Another theme takes the custom values off again; Custom brings them back.
  await theme(page, "light");
  expect(await page.evaluate(() => document.documentElement.style.getPropertyValue("--bg"))).toBe("");
  await page.getByRole("button", { name: /viewer/ }).click();
  await page.getByRole("menuitemradio", { name: "Custom" }).click();
  expect(await page.evaluate(() => document.documentElement.style.getPropertyValue("--bg"))).toBe("#0a1f2b");
});

test("custom colors: unreadable choices are flagged, not blocked, and Fix it makes them pass axe", async ({ page }) => {
  test.setTimeout(300_000);
  await signIn(page, "/appearance");
  // Pale grey text and a yellow accent on white.
  await setColors(page, {
    Header: "#ffffff",
    Accent: "#ffeb3b",
    "Page background": "#ffffff",
    Panel: "#ffffff",
    Text: "#cccccc",
  });
  await expect(page.getByRole("status").first()).toContainText("may be hard to read. You can still use these colors");
  await expect(hardToRead(page).first()).toBeVisible();
  const pairs = page.getByRole("table", { name: "Contrast of each pair of colors" });
  await expect(pairs.getByRole("row", { name: /Text on a panel/ })).toContainText("1.6:1");
  await page.screenshot({ path: "test-results/appearance-unreadable.png", fullPage: true });

  // Not blocked: they can be used as they are, and axe sees what the check said.
  await page.getByRole("button", { name: "Use these colors" }).click();
  await page.goto("/");
  const unfixed = await new AxeBuilder({ page }).withTags(AA_TAGS).analyze();
  expect(unfixed.violations.map((v) => v.id)).toContain("color-contrast");

  // Fix it, one row at a time: the text first. Undo puts it back.
  await page.goto("/appearance");
  await page.getByRole("button", { name: "Fix it: Text on a panel" }).click();
  await expect(page.getByText(/^Fixed Text on a panel: Text #cccccc → #/)).toBeVisible();
  await expect(pairs.getByRole("row", { name: /Text on a panel/ })).toContainText("Readable");
  await expect(hardToRead(page).first()).toBeVisible(); // the accent still is
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByLabel("Text as hex")).toHaveValue("#cccccc");

  await page.getByRole("button", { name: "Fix all" }).click();
  await expect(page.getByText(/^Fixed: /)).toBeVisible();
  await expect(page.getByRole("status").first()).toContainText("Every pair reaches WCAG AA");
  await expect(hardToRead(page)).toHaveCount(0);
  // The page background and the panel are the user's look: not touched.
  await expect(page.getByLabel("Page background as hex")).toHaveValue("#ffffff");
  await page.getByRole("button", { name: "Use these colors" }).click();
  await axeClean(page, "fixed custom colors", AA_TAGS);
  await page.screenshot({ path: "test-results/appearance-fixed.png", fullPage: true });

  // Reset forgets them and follows the system again.
  await page.goto("/appearance");
  await page.getByRole("button", { name: "Reset" }).click();
  await expect(page.getByText("Your colors are forgotten")).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.dataset.theme)).toBeUndefined();
  expect(await page.evaluate(() => localStorage.getItem("ductus.colors"))).toBeNull();
});

test("a half-typed color is flagged and not applied", async ({ page }) => {
  await signIn(page, "/appearance");
  const hex = page.getByLabel("Accent as hex");
  await hex.fill("#2f5");
  await expect(hex).toHaveAttribute("aria-invalid", "false"); // #rgb is a color
  await hex.fill("#2f5b");
  await expect(hex).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText("Use a color like #2f5bd3.")).toBeVisible();
});

test("a phone-sized screen gets the navigation on top and no sideways page scroll", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  for (const path of [
    "/",
    "/interfaces",
    "/interfaces/adt",
    "/interfaces/orders?tab=messages",
    "/interfaces/billing?tab=history",
    "/quarantine",
    "/hotspots",
    "/impact?vendor=Epic%20Systems",
    "/assets",
    "/assets?kind=certificate&name=senders-ca",
    "/assets?kind=code&name=lib%2Fpatients.ts",
    "/find?q=orders",
    "/owners",
    "/documentation",
    "/interfaces/orders",
    "/retention",
    "/drain",
    "/api-reference",
    "/appearance",
  ]) {
    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expect(
      page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Interfaces" }),
    ).toBeVisible();
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(overflow, path).toBeLessThanOrEqual(0);
  }
  await page.screenshot({ path: "test-results/phone-messages.png" });
});

test("signing out ends the session", async ({ page }) => {
  await signIn(page);
  await page.getByRole("button", { name: /viewer/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(page).toHaveURL(/\/sign-in/);
  await page.goto("/interfaces");
  await expect(page).toHaveURL(/\/sign-in/);
});

test("company-defined documentation: on the interface, missing flagged, filtered by value, listed with gaps", async ({
  page,
}) => {
  await signIn(page, "/interfaces/adt");
  const card = page.getByRole("region", { name: "Documentation" });
  await expect(card).toContainText("Data classification");
  await expect(card.getByText("PHI", { exact: true })).toBeVisible();
  await expect(card.getByText("BAA signed")).toBeVisible();
  await expect(card.getByText("Mar 2, 2026")).toBeVisible();
  await expect(card.getByText("Sunquest Lab", { exact: true })).toBeVisible();
  await expect(card.getByRole("link", { name: /wiki\.example\.org\/adt/ })).toHaveAttribute(
    "href",
    "https://wiki.example.org/adt",
  );
  // A destination's own fields.
  await expect(page.getByRole("region", { name: "lab" }).getByRole("link", { name: /adt-lab/ })).toBeVisible();
  // Read-only: the files are the source of truth, and a viewer has nothing to edit here.
  await expect(card.getByRole("button")).toHaveCount(0);

  // Orders lacks a required value: said in words, not just color.
  await page.goto("/interfaces/orders");
  await expect(page.getByRole("region", { name: "Documentation" }).getByText("Missing")).toBeVisible();

  // The interface list filters by a field and a value, in the URL.
  await page.goto("/interfaces");
  const rows = page.locator("tbody tr");
  await expect(rows).toHaveCount(4);
  await page.getByLabel("Documentation field").selectOption({ label: "BAA signed" });
  await page.getByLabel("Documentation value").selectOption("No value");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("orders");
  await expect(page).toHaveURL(/field=baa_signed&value=__no_value__/);
  await page.getByLabel("Documentation value").selectOption("no");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("billing");
  await page.reload();
  await expect(rows).toHaveCount(1);

  // The page of everything: gaps per required field, a click narrows to them.
  await page.goto("/documentation");
  await expect(page.getByRole("heading", { level: 1, name: "Documentation" })).toBeVisible();
  const required = page.getByRole("list", { name: "Required fields" });
  await expect(required).toContainText("Data classification (required)");
  await expect(required).toContainText("All 4 have it");
  // 4 interfaces and 11 resources (the EMPI, the six certificate servers, the directory, orders'
  // certificate, the CA of its senders' and site-a-in's link certificate).
  await required.getByRole("button", { name: "1 of 15 missing" }).click();
  await expect(page).toHaveURL(/field=baa_signed/);
  const interfaces = page.getByRole("region", { name: "Interfaces" });
  await expect(interfaces.locator("tbody tr")).toHaveCount(1);
  await expect(interfaces).toContainText("orders");
  await expect(interfaces.getByText("Missing")).toBeVisible();
  await expect(page.getByRole("region", { name: "Resources" })).toContainText("None match");
  // Every entry, unfiltered: the resource shows its value too.
  await page.getByLabel("Documentation field").selectOption("Any");
  await expect(page.getByRole("region", { name: "Resources" })).toContainText("api empi");
  await expect(page.getByRole("region", { name: "Destinations" })).toContainText("adt.lab");
  await page.screenshot({ path: "test-results/documentation.png" });
});
