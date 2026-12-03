import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import {
  chromium,
  expect,
} from "../../client/node_modules/@playwright/test/index.mjs";

const origin = "http://127.0.0.1:8080";
const png = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a0Z8AAAAASUVORK5CYII=",
  "base64",
);
const files = ["first", "second", "added", "stale"].map((name) => ({
  path: `client/app/tests/visual/baselines/desktop/${name}.png`,
  before: name !== "added",
  after: true,
}));
const assets = new Map([
  ["/", ["index.html", "text/html"]],
  ["/review.css", ["review.css", "text/css"]],
  ["/review.mjs", ["review.mjs", "text/javascript"]],
]);

const browser = await chromium.launch();
try {
  const page = await browser.newPage({
    viewport: { width: 1100, height: 800 },
  });
  const images = [];
  await page.route(`${origin}/**`, async (route) => {
    const { pathname } = new URL(route.request().url());
    const asset = assets.get(pathname);
    if (asset) {
      const [name, contentType] = asset;
      return route.fulfill({
        path: fileURLToPath(new URL(name, import.meta.url)),
        contentType,
      });
    }
    if (pathname === "/manifest.json") {
      return route.fulfill({ json: { commit: "1234567890abcdef", files } });
    }
    if (/^\/image\/\d+\/(before|after)$/.test(pathname)) {
      images.push(pathname);
      if (pathname === "/image/3/after") return route.fulfill({ status: 409 });
      return route.fulfill({ body: png, contentType: "image/png" });
    }
    return route.fulfill({ status: 404 });
  });

  await page.goto(origin);
  const before = page.getByRole("img", { name: "Baseline screenshot" });
  const after = page.getByRole("img", { name: "Worktree screenshot" });
  const stage = page.locator("#stage");
  const heading = page.locator("#selection");
  const amount = page.getByRole("slider");
  const mode = (name) => page.getByRole("button", { name });
  const press = (key) => page.keyboard.press(key);
  await expect(
    page.getByText("origin/main @ 1234567890ab → worktree"),
  ).toBeVisible();
  await expect(heading).toContainText("1 / 4");
  await expect(before).toBeVisible();
  await expect(after).toBeVisible();
  assert.equal(images.length, 2);
  assert.deepEqual(
    new Set(images),
    new Set(["/image/0/after", "/image/0/before"]),
  );
  assert.ok((await before.boundingBox()).x < (await after.boundingBox()).x);

  await press("2");
  await expect(mode("Swipe")).toHaveAttribute("aria-pressed", "true");
  assert.equal((await before.boundingBox()).x, (await after.boundingBox()).x);
  await press("ArrowRight");
  await expect(amount).toHaveValue("55");
  await expect(page.locator(".after")).toHaveCSS(
    "clip-path",
    "inset(0px 0px 0px 55%)",
  );
  const box = await stage.boundingBox();
  await page.mouse.move(box.x + box.width * 0.55, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.25, box.y + box.height / 2);
  await page.mouse.up();
  await expect(amount).toHaveValue("25");

  await press("3");
  await press("ArrowLeft");
  await expect(mode("Onion skin")).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".after")).toHaveCSS("opacity", "0.45");
  await press("j");
  await expect(heading).toContainText("2 / 4");
  await expect(after).toHaveAttribute("src", "/image/1/after");
  await expect(page.locator(".after")).toHaveCSS("opacity", "0.45");

  await press("j");
  await expect(heading).toContainText("3 / 4");
  await expect(page.getByText("Not on origin/main")).toBeVisible();
  await expect(after).toBeVisible();
  assert.ok(!images.includes("/image/2/before"));
  await press("k");
  await expect(heading).toContainText("2 / 4");
  await expect(mode("Onion skin")).toHaveAttribute("aria-pressed", "true");
  await press("1");
  await expect(mode("Side by side")).toHaveAttribute("aria-pressed", "true");

  await press("2");
  await press("j");
  await press("j");
  await expect(heading).toContainText("4 / 4");
  await expect(
    page.getByText("Could not load this screenshot. Reopen the review."),
  ).toBeVisible();
  await expect(mode("Side by side")).toHaveAttribute("aria-pressed", "true");
} finally {
  await browser.close();
}
