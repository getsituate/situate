import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { join } from "node:path";
import { readImageLock, root } from "../../../../tools/ci-image.mjs";

const { defineConfig } = createRequire(join(root, "client/package.json"))(
  "@playwright/test",
);
assert(
  process.platform === "linux" &&
    process.arch === "x64" &&
    process.env.SITUATE_CI_IMAGE === readImageLock(root).image,
  "Use the locked Linux/amd64 container for email screenshots.",
);

const report = join(root, "test-results/email-visual");
export default defineConfig({
  testDir: ".",
  testMatch: "emails.spec.mjs",
  snapshotPathTemplate: "{testDir}/baselines/{arg}{ext}",
  outputDir: join(report, "results"),
  reporter: [
    ["list"],
    ["html", { outputFolder: join(report, "html"), open: "never" }],
  ],
  updateSnapshots:
    process.env.EMAIL_BASELINE_UPDATE === "1" ? "changed" : "none",
  forbidOnly: true,
  workers: 1,
  use: {
    browserName: "chromium",
    locale: "en-US",
    timezoneId: "UTC",
    deviceScaleFactor: 1,
    serviceWorkers: "block",
    javaScriptEnabled: false,
  },
  expect: {
    toHaveScreenshot: {
      fullPage: true,
      animations: "disabled",
      threshold: 0.01,
      maxDiffPixels: 0,
    },
  },
});
