import { defineConfig, devices } from "@playwright/test";

// The pages at a thousand interfaces and users (scripts/bench-pages.sh starts the engine): times
// printed, accessibility checked. One worker, so the times aren't shared with another browser.
export default defineConfig({
  testDir: "bench",
  testMatch: "*.bench.ts",
  outputDir: "test-results/bench",
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: 120_000,
  reporter: [["line"]],
  use: {
    baseURL: process.env.DUCTUS_URL ?? "http://127.0.0.1:7764",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    ...devices["Desktop Chrome"],
    viewport: { width: 1360, height: 900 },
  },
});
