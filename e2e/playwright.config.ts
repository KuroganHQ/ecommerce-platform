import { defineConfig, devices } from "@playwright/test";

// End-to-end suites against the running compose stack (`make up`, then `make e2e`).
// Ports come from the environment / .env (HTTP_PORT, MAILPIT_UI_PORT).
const port = process.env.HTTP_PORT ?? "8080";
// These suites mutate/read the demo tenant's flow clock, flow definitions or
// newsletter confirmation template. File-local serial mode cannot isolate them.
const themes = ["admin/theme-ai.spec.ts", "admin/theme-github.spec.ts", "admin/themes.spec.ts"];
const sharedState = [
  "admin/flows.spec.ts",
  "checkout/flows.spec.ts",
  "checkout/reviews.spec.ts",
  "admin/newsletter.spec.ts",
  "storefront/newsletter.spec.ts",
  "admin/ai.spec.ts",
  "admin/ai-alt-texts.spec.ts",
  "admin/ecomail.spec.ts",
];
const security = [
  "checkout/platform-isolation.spec.ts",
  "checkout/same-origin-start.spec.ts",
  "checkout/fixation.spec.ts",
  "checkout/restore.spec.ts",
  "checkout/identity-isolation.spec.ts",
];

export default defineConfig({
  testDir: ".",
  testMatch: "**/*.spec.ts",
  // Machine budget (spec §15): at most 4 workers.
  workers: 4,
  fullyParallel: false,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  reporter: [["list"]],
  use: {
    baseURL: `http://admin.localhost:${port}`,
    trace: "retain-on-failure",
    locale: "en-US",
    viewport: { width: 1280, height: 860 },
  },
  projects: [
    {
      name: "chromium-setup",
      testMatch: "fixtures.setup.ts",
      use: { ...devices["Desktop Chrome"], viewport: { width: 1280, height: 860 } },
    },
    {
      name: "chromium",
      testIgnore: [...sharedState, ...themes],
      dependencies: ["chromium-setup"],
      use: { ...devices["Desktop Chrome"], viewport: { width: 1280, height: 860 } },
    },
    {
      // WP26: the cross-subdomain checkout handoff must also work in Firefox.
      name: "firefox",
      testMatch: "checkout/handoff.spec.ts",
      dependencies: ["chromium-setup"],
      use: { ...devices["Desktop Firefox"], viewport: { width: 1280, height: 860 } },
    },
    {
      name: "firefox-security",
      testMatch: security,
      dependencies: ["chromium-setup"],
      use: { ...devices["Desktop Firefox"], viewport: { width: 1280, height: 860 } },
    },
    {
      name: "webkit-security",
      testMatch: security,
      dependencies: ["chromium-setup"],
      use: { ...devices["Desktop Safari"], viewport: { width: 1280, height: 860 } },
    },
    {
      name: "chromium-shared-state",
      testMatch: sharedState,
      dependencies: ["chromium"],
      workers: 1,
      use: { ...devices["Desktop Chrome"], viewport: { width: 1280, height: 860 } },
    },
    {
      // These suites publish/reset the demo shop and derive revision numbers from
      // its latest revision. Keep those mutations exclusive, including storefront
      // readers in the regular project. Global concurrency remains capped at four.
      name: "chromium-themes",
      testMatch: themes,
      dependencies: ["chromium-shared-state"],
      workers: 1,
      use: { ...devices["Desktop Chrome"], viewport: { width: 1280, height: 860 } },
    },
  ],
});
