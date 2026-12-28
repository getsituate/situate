import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";

const { expect, test } = createRequire(
  new URL("../../../../client/package.json", import.meta.url),
)("@playwright/test");

const purposes = [
  "admin",
  "sign-in",
  "restart",
  "delete-copy",
  "delete-account",
];
let messages;
test.beforeAll(() => {
  test.setTimeout(300_000);
  messages = JSON.parse(
    execFileSync("python3", ["render.py"], {
      cwd: import.meta.dirname,
      encoding: "utf8",
    }),
  );
  expect(Object.keys(messages).sort()).toEqual([...purposes].sort());
});

for (const name of purposes) {
  for (const width of [800, 320]) {
    for (const colorScheme of ["light", "dark"]) {
      test(`${name} at ${width}px in ${colorScheme} mode`, async ({ page }) => {
        const { html, code } = messages[name];
        await page.route("**/*", (route) => route.abort());
        await page.setViewportSize({ width, height: 800 });
        await page.emulateMedia({ colorScheme });
        await page.setContent(html);
        await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
        await expect(page.getByText(code, { exact: true })).toBeVisible();
        await page
          .getByRole("img", { name: "Situate" })
          .evaluate((image) => image.decode());
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBe(width);
        await expect(page).toHaveScreenshot(
          `${name}-${width}x800-${colorScheme}.png`,
        );

        await page.locator("img").evaluate((img) => img.removeAttribute("src"));
        await expect(page.getByText(/Never share this code/)).toBeVisible();
        await page.getByText(code, { exact: true }).selectText();
        expect(await page.evaluate(() => getSelection().toString())).toBe(code);
      });
    }
  }
}
