import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests/browser",
  outputDir: "../test-results/admin-browser",
  forbidOnly: !!process.env.CI,
  retries: 0,
  reporter: process.env.CI ? "line" : "list",
  workers: 2,
  webServer: {
    command: "node ../scripts/browser-server.mjs",
    wait: {
      stdout:
        /SITUATE_BROWSER_URL=(?<situate_browser_url>http:\/\/127\.0\.0\.1:\d+)/,
    },
    stdout: "pipe",
    gracefulShutdown: { signal: "SIGTERM", timeout: 5000 },
  },
});
