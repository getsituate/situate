import assert from "node:assert/strict";
import { test } from "node:test";
import { once } from "node:events";
import { mkdtemp, mkdir, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createRequire } from "node:module";
import { createBuildServer, createPreviewServer } from "./site.mjs";
import { checkWaitlist } from "./waitlist.browser.test.mjs";
import { checkEngineering } from "./engineering/browser.mjs";
import { engineeringIndex } from "./engineering/render.mjs";
import { checkPrinciples } from "./principles.browser.test.mjs";
import { checkDownload } from "./download.browser.test.mjs";
import { checkAnalytics } from "./analytics.browser.mjs";
import { checkLegal } from "./legal/browser.test.mjs";

const navigationLabels = ["Home", "Use cases", "Principles", "Guides", "Blog"];
const require = createRequire(import.meta.url);
const { chromium } = require(
  process.env.WEBSITE_PLAYWRIGHT_MODULE ||
    process.env.PLAYWRIGHT_MODULE ||
    "../client/node_modules/playwright",
);
test("Website layout, navigation and interactions", async () => {
  const server = process.env.WEBSITE_BUILD
    ? createBuildServer(process.env.WEBSITE_BUILD)
    : createPreviewServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const origin = `http://127.0.0.1:${server.address().port}`;
  const proofs = process.env.WEBSITE_SCREENSHOTS
    ? resolve(process.env.WEBSITE_SCREENSHOTS)
    : await mkdtemp(join(tmpdir(), "situate-website-"));
  await mkdir(proofs, { recursive: true });
  let browser;
  let checks = 0;

  async function inspect(page, route) {
    await page.evaluate(async () => {
      const images = [...document.images].filter((image) =>
        image.getAttribute("src"),
      );
      for (const image of images) image.loading = "eager";
      await Promise.all(images.map((image) => image.decode().catch(() => {})));
    });
    assert.equal(await page.locator("h1").count(), 1, route);
    assert.ok(!(await page.locator("body").innerText()).includes("{{"), route);
    const result = await page.evaluate(() => ({
      width: innerWidth,
      content: document.documentElement.scrollWidth,
      brokenImages: [...document.images]
        .filter(
          (image) =>
            image.getAttribute("src") &&
            (!image.complete || image.naturalWidth === 0),
        )
        .map((image) => image.src),
      missingTargets: [...document.querySelectorAll('a[href^="#"]')]
        .filter((link) => !document.getElementById(link.hash.slice(1)))
        .map((link) => link.hash),
    }));
    assert.ok(
      result.content <= result.width + 1,
      `${route}: overflow ${result.content}/${result.width}`,
    );
    assert.deepEqual(result.brokenImages, [], route);
    assert.deepEqual(result.missingTargets, [], route);
    const clipped = await page.evaluate(() =>
      [
        ...document.querySelectorAll(
          "main h1, main h2, main h3, main p, main blockquote, main li, main dt, main dd",
        ),
      ]
        .filter((element) => {
          const rect = element.getBoundingClientRect();
          return (
            rect.width > 0 &&
            (rect.left < -1 ||
              rect.right > innerWidth + 1 ||
              element.scrollWidth > element.clientWidth + 1)
          );
        })
        .map((element) => element.textContent.trim()),
    );
    assert.deepEqual(clipped, [], `${route}: clipped copy`);
    checks += 1;
  }

  async function followSourceLink(page) {
    const destination = "https://github.com/getsituate/situate";
    await page.route(destination, (route) =>
      route.fulfill({ contentType: "text/html", body: "" }),
    );
    await page.locator(".hero-source").press("Enter");
    await page.waitForURL(destination);
    await page.goBack();
    await page.waitForURL(origin + "/");
  }

  async function inspectAgenda(page, canReplay = false) {
    const reel = page.locator(".hero-reel");
    assert.ok(
      await reel
        .getByRole("img", { name: /one click shows four meetings/ })
        .isVisible(),
    );
    assert.equal(await reel.locator(".reel-controls").isVisible(), canReplay);
    assert.ok(await reel.locator(".reel-board").isVisible());
    assert.deepEqual(await reel.locator("time").allTextContents(), [
      "09:00",
      "11:00",
      "14:30",
      "16:00",
    ]);
    assert.match(
      await reel.locator(".day-list").innerText(),
      /Maya Chen · Daniel Brooks[\s\S]*Alex Reed[\s\S]*Sarah Miller[\s\S]*James Wilson/,
    );
    assert.equal(await reel.locator(".day-art:visible").count(), 4);
    const fits = await reel.evaluate((el) => {
      const area = el.querySelector(".reel-window").getBoundingClientRect();
      return [...el.querySelectorAll(".day-event")].every((event) => {
        const card = event.getBoundingClientRect();
        return (
          card.bottom <= area.bottom &&
          card.right <= area.right &&
          event.scrollWidth <= event.clientWidth + 1
        );
      });
    });
    assert.ok(fits, "All four meetings fit the window");
    checks++;
  }

  async function checkHeroPlayback(page, mobile = false) {
    await page.clock.install();
    await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 1000);
    await page.goto(origin + "/");
    const reel = page.locator(".hero-reel");
    const stage = page.locator(".hero-stage");
    const button = (name) => reel.getByRole("button", { name });
    const opacity = (selector) =>
      reel
        .locator(selector)
        .evaluate((el) => Number(getComputedStyle(el).opacity));
    const advance = (ms) => page.clock.runFor(ms);
    await button("Pause animation").waitFor();
    if (mobile) {
      const draft = reel.locator(".reel-chat .reel-typed");
      const first = await draft.textContent();
      await advance(5000);
      assert.equal(await draft.textContent(), first);
      await stage.scrollIntoViewIfNeeded();
    }
    await button("Pause animation").hover();
    const before = await stage.boundingBox();
    await advance(2500);
    assert.equal(await opacity(".reel-response div:last-child"), 1);
    assert.equal(await opacity(".reel-today"), 0);
    await button("Pause animation").press("Space");
    const resume = button("Resume animation");
    const pose = await reel.locator(".reel-actor").innerHTML();
    await advance(5000);
    assert.equal(await reel.locator(".reel-actor").innerHTML(), pose);
    await resume.press("Enter");
    await advance(2100);
    assert.ok(await reel.locator(".reel-thinker").isVisible());
    assert.equal(await opacity(".reel-again"), 1);
    await advance(1800);
    assert.equal(await opacity(".reel-sketch"), 1);
    await advance(1800);
    const request = await reel.locator(".reel-build .reel-typed").textContent();
    assert.match(request, /^Build me/);
    assert.doesNotMatch(request, /left off\./);
    await advance(3300);
    assert.equal(await opacity(".reel-work > div:last-child"), 1);
    assert.equal(await opacity(".reel-today"), 1);
    assert.ok((await opacity(".reel-today .reel-spark")) > 0.5);
    const today = await reel.locator(".reel-today").boundingBox();
    const files = await reel.locator(".reel-side > div").first().boundingBox();
    assert.ok(files.y < today.y && today.width > before.width * 0.45);
    if (mobile) {
      await button("Skip to the agenda").press("Enter");
      assert.ok(await reel.locator(".reel-replay:focus").count());
    } else {
      await advance(1300);
      assert.equal(await opacity(".reel-morning"), 1);
      await advance(1420);
      const cursor = await reel.locator(".reel-cursor").boundingBox();
      assert.equal(await opacity(".reel-cursor"), 1);
      assert.ok(
        cursor.x > today.x &&
          cursor.x < today.x + today.width &&
          cursor.y > today.y &&
          cursor.y < today.y + today.height,
      );
      await advance(2100);
    }
    await inspectAgenda(page, true);
    assert.deepEqual(await stage.boundingBox(), before);
    await advance(20000);
    assert.ok(await reel.locator(".reel-chat").isHidden());
    const replay = button("Replay animation");
    await replay.press("Enter");
    assert.ok(await reel.locator(".reel-pause:focus").count());
    assert.ok(await reel.locator(".reel-chat").isVisible());
    assert.equal(await opacity(".reel-response div:last-child"), 0);
    await advance(2500);
    assert.equal(await opacity(".reel-response div:last-child"), 1);
    await button("Pause animation").press("Space");
    await button("Skip to the agenda").press("Enter");
    await replay.click();
    assert.ok(await button("Pause animation").isVisible());
    await advance(16500);
    assert.ok(await replay.isVisible());
    assert.ok(
      await page.locator(".meeting-demo [data-screen=chat]").isVisible(),
    );
    checks++;
  }

  async function inspectHero(page, noScript = false) {
    assert.match(
      await page.locator(".hero-product").innerText(),
      /assistant can build tools/,
    );
    assert.equal(
      await page.locator(".hero-source").getAttribute("href"),
      "https://github.com/getsituate/situate",
    );
    assert.equal(
      await page.locator(".hero-actions .button").getAttribute("href"),
      "#download",
    );
    assert.equal(
      await page.locator(".hero-actions .subtle-link").getAttribute("href"),
      "#try",
    );
    assert.deepEqual(
      await page
        .locator(".hero-choices a")
        .evaluateAll((links) => links.map((a) => a.getAttribute("href"))),
      [
        "#plugins",
        "/principles.html#your-files",
        "/principles.html#data-access",
        "/principles.html#open-development",
      ],
    );
    assert.equal(
      await page.locator(".hero-stage figcaption, .hero .replay").count(),
      0,
    );
    const { width, height } = page.viewportSize();
    const reel = page.locator(".hero-reel");
    if (noScript) {
      assert.ok(await reel.isHidden());
      const screenshot = page.locator(".hero-stage picture img");
      assert.ok(await screenshot.isVisible());
      assert.ok((await screenshot.boundingBox()).y < height);
      const path = await screenshot.evaluate(async (img) => {
        await img.decode();
        return new URL(img.currentSrc).pathname;
      });
      assert.equal(
        path,
        width <= 520 || (width > 650 && width <= 900)
          ? "/media/projects-narrow.webp"
          : "/media/projects.webp",
      );
    } else {
      await inspectAgenda(page);
      assert.ok((await reel.boundingBox()).y < height);
    }
    assert.equal(
      await page.locator(".overview-link").getAttribute("href"),
      "/principles.html",
    );
    const layout = await page.evaluate(() => {
      const rect = (selector) =>
        document.querySelector(selector).getBoundingClientRect();
      return {
        copy: rect(".hero-copy"),
        stage: rect(".hero-stage"),
        choices: rect(".hero-choices"),
        trial: rect("#try"),
        story: rect("#story"),
        width: innerWidth,
      };
    });
    assert.ok(layout.stage.bottom < layout.choices.top);
    assert.ok(layout.choices.bottom < layout.trial.top);
    assert.ok(layout.trial.bottom < layout.story.top);
    if (layout.width > 650) assert.ok(layout.copy.right < layout.stage.left);
    else assert.ok(layout.copy.bottom < layout.stage.top);
    checks++;
  }

  async function checkHikingDashboard(page) {
    const hike = page.locator(".hike");
    const distance = hike.getByRole("radio", { name: "Distance" });
    const ascent = hike.getByRole("radio", { name: "Ascent" });
    const summary = hike.locator(".hike-current:visible");
    const totals = hike.getByRole("list").getByRole("listitem");
    assert.ok(await distance.isChecked());
    assert.match(await summary.innerText(), /80%[\s\S]*32 of 40 km/);
    assert.equal(await totals.count(), 6);
    assert.match(await totals.last().innerText(), /Jun 8\s+32/);
    const height = (await hike.boundingBox()).height;
    await distance.press("ArrowRight");
    assert.ok(await ascent.isChecked());
    assert.match(await summary.innerText(), /60%[\s\S]*900 of 1,500 m/);
    assert.match(await totals.last().innerText(), /Jun 8\s+900/);
    assert.equal((await hike.boundingBox()).height, height);
    await ascent.press("ArrowLeft");
    assert.ok(await distance.isChecked());
    checks++;
  }

  async function checkBriefingPlayback(page) {
    const example = page.locator(".briefing");
    const press = (name) =>
      example.getByRole("button", { name, exact: true }).press("Enter");
    const remaining = () =>
      page.evaluate(
        () =>
          CSS.highlights
            .get("briefing-tail")
            ?.values()
            .next()
            .value.toString() ?? "",
      );
    await press("Run now");
    await page.clock.runFor(1300);
    const tail = await remaining();
    assert.doesNotMatch(tail, /12 new emails/);
    assert.match(tail, /Sam booked[\s\S]*Peakline Solar/);
    await press("Show all");
    assert.equal(await remaining(), "");
    await press("Replay");
    assert.ok(await remaining());
    await page.clock.runFor(5000);
    assert.equal(await remaining(), "");
    await press("Replay");
    await press("Back to Activity");
    await page.clock.runFor(5000);
    assert.ok(await example.locator(".briefing-chat").isHidden());
    assert.equal(await remaining(), "");
    await page.setViewportSize({ width: 320, height: 568 });
    await press("Run now");
    await page.clock.runFor(600);
    const heading = await example.getByRole("heading").boundingBox();
    const header = await page.locator(".header").boundingBox();
    const skip = await example
      .getByRole("button", { name: "Show all" })
      .boundingBox();
    assert.ok(heading.y >= header.y + header.height);
    assert.ok(skip.y + skip.height <= page.viewportSize().height);
    assert.ok(await remaining());
    await page.emulateMedia({ reducedMotion: "reduce" });
    await example
      .getByRole("button", { name: "Show all" })
      .waitFor({ state: "hidden" });
    assert.equal(await remaining(), "");
    checks++;
  }

  async function checkMorningBriefing(page, width) {
    const example = page.locator(".briefing");
    const run = example.getByRole("button", { name: "Run now" });
    const response = example.locator(".briefing-chat");
    const before = await example.boundingBox();
    assert.match(
      await example.innerText(),
      /Activity[\s\S]*Every day at 8:00 AM/,
    );
    assert.ok(await response.isHidden());
    await run.press("Enter");
    assert.ok(await response.isVisible());
    assert.equal((await example.boundingBox()).height, before.height);
    assert.ok(
      await response
        .getByRole("heading")
        .evaluate((el) => el === document.activeElement),
    );
    assert.ok(await response.locator(".briefing-play").isHidden());
    assert.equal(await response.locator("blockquote").count(), 2);
    assert.match(
      await response.innerText(),
      /12 new emails[\s\S]*300 prints[\s\S]*Pinebay Rail/,
    );
    await inspect(page, `briefing-${width}`);
    await page.keyboard.press("Tab");
    assert.equal(
      await page.locator(":focus").getAttribute("aria-label"),
      "Back to Activity",
    );
    await page.keyboard.press("Enter");
    assert.ok(await run.evaluate((el) => el === document.activeElement));
    checks++;
  }

  async function checkMeetingChats(page) {
    const demo = page.locator(".meeting-demo");
    const press = (name) =>
      demo.getByRole("button", { name, exact: true }).press("Enter");
    const today = demo.locator('.demo-sidebar [data-go="today"]');
    const result = demo.locator(".demo-result:visible");
    const tip = demo.locator(".demo-guide");
    const start = async () => {
      await press("Start demo");
      await press("Microsoft 365 / Outlook");
      assert.ok(await today.isHidden());
      assert.ok(await demo.locator(".demo-pending:visible").isVisible());
    };

    const send = demo.getByRole("button", { name: "Start demo" });
    const cue = send.locator(".send-cue");
    const playState = () =>
      cue.evaluate((el) => el.getAnimations()[0]?.playState);
    assert.equal(await playState(), undefined);
    await demo.scrollIntoViewIfNeeded();
    await send.locator(".send-cue.point").waitFor();
    assert.equal(
      await cue.evaluate((el) => getComputedStyle(el).animationIterationCount),
      "infinite",
    );
    await send.hover();
    assert.equal(
      await send.evaluate((el) => getComputedStyle(el).backgroundColor),
      "rgba(0, 0, 0, 0)",
    );
    await press("Pause arrow animation");
    assert.equal(await playState(), "paused");
    await press("Resume arrow animation");
    assert.equal(await playState(), "running");
    await start();
    await page.clock.runFor(1300);
    assert.equal(await demo.locator(".demo-call:visible").count(), 1);
    await press("Skip to result");
    assert.ok(await today.isVisible());
    assert.match(await result.innerText(), /Today is ready/);
    assert.ok(await demo.locator(".day-list").isHidden());
    await press("Start over");
    await start();
    await press("Start over");
    await page.clock.runFor(4000);
    assert.ok(await today.isHidden());
    await send.focus();
    await demo.dispatchEvent("pointermove");
    await page.clock.runFor(3000);
    assert.ok(await tip.isHidden());
    await page.clock.runFor(600);
    assert.ok(await tip.locator('[data-tip="request"]').isVisible());
    await page.keyboard.press("Escape");
    await page.clock.runFor(4000);
    assert.ok(await tip.isHidden());

    await start();
    await page.clock.runFor(3300);
    assert.equal(await demo.locator(".demo-call:visible").count(), 3);
    assert.ok(await result.isVisible());
    assert.ok(await today.isVisible());
    await page.clock.runFor(3800);
    assert.ok(await tip.locator('[data-tip="done"]').isVisible());
    await demo
      .locator(".demo-scroll:visible")
      .dispatchEvent("scroll", { bubbles: false });
    assert.ok(await tip.isVisible());
    await press("Dismiss hint");
    assert.ok(await result.isVisible());
    const call = demo.locator(".demo-call:visible").first();
    await call.locator("summary").press("Enter");
    assert.match(await call.innerText(), /Maya Chen and Daniel Brooks/);
    await today.press("Enter");
    assert.match(
      await demo.locator(".day-heading").innerText(),
      /Microsoft 365/,
    );
    await press("Adapt plugin");
    await press("What I promised each person");
    await page.clock.runFor(1500);
    assert.ok(await result.isHidden());
    assert.ok(await demo.locator(".day-list").isHidden());
    await page.emulateMedia({ reducedMotion: "reduce" });
    await result.waitFor();
    assert.match(await result.innerText(), /I updated Today/);
    assert.equal(
      await demo.evaluate((el) => el.getAnimations({ subtree: true }).length),
      0,
    );
    await today.press("Enter");
    assert.match(
      await demo.locator(".day-list").innerText(),
      /Send Daniel the final crop sizes/,
    );
    checks += 1;
  }

  async function browseMeetingFiles(demo, width) {
    const tree = demo.locator(".demo-file-list");
    assert.equal(await tree.locator("button[data-go]").count(), 10);
    const search = tree.getByRole("searchbox");
    await search.fill("nobody");
    assert.ok(await tree.getByText(/No matching files/).isVisible());
    await search.fill("Daniel");
    assert.equal(await tree.locator("[data-go]:visible").count(), 2);
    const folder = tree.locator("details:visible summary");
    await folder.press("Enter");
    assert.equal(await tree.locator("[data-go]:visible").count(), 0);
    await folder.press("Enter");
    await tree
      .getByRole("button", { name: "Photo selection.md" })
      .press("Enter");
    const source = demo.locator(".demo-source:visible");
    await demo.getByRole("button", { name: "View source" }).press("Enter");
    assert.match(
      await source.innerText(),
      /^# Photo selection[\s\S]*frames 8 and 12/,
    );
    await demo
      .getByRole("button", { name: "Read", exact: true })
      .press("Enter");
    assert.match(
      await demo.locator(".demo-document:visible mark").innerText(),
      /frames 8 and 12/,
    );
    await inspect(demo.page(), `meeting/files-${width}`);
    await demo.getByRole("button", { name: "Go back" }).press("Enter");
    assert.equal(
      await demo.locator(":focus").innerText(),
      "Photo selection.md",
    );
  }

  async function agendaSnapshot(view) {
    const labels = await view
      .locator(".day-title, .day-date, .day-event")
      .allInnerTexts();
    const cards = await view.locator(".day-card").evaluateAll((items) =>
      items.map((card) => ({
        color: getComputedStyle(card).backgroundColor,
        accent: getComputedStyle(card).borderLeftColor,
        illustrated:
          card.querySelector(".day-art").getBoundingClientRect().width > 0,
      })),
    );
    return { labels, cards };
  }

  async function tryMeetingDemo(page, width) {
    const trial = page.locator("#try");
    const demo = trial.locator(".meeting-demo");
    const press = (name) =>
      demo
        .getByRole("button", { name, exact: typeof name === "string" })
        .press("Enter");
    const navigate = async (name) => {
      if (width <= 880) await press("Open navigation");
      await demo
        .locator(".demo-sidebar")
        .getByRole("button", { name, exact: true })
        .press("Enter");
    };
    const viewport = page.viewportSize();
    if (width <= 390) {
      await page.setViewportSize({ width, height: width === 320 ? 568 : 667 });
      await trial.evaluate((el) => el.scrollIntoView());
    }
    const send = demo.getByRole("button", { name: "Start demo" });
    const cue = send.locator(".send-cue");
    assert.ok(await cue.isVisible());
    assert.ok(await demo.locator('[data-action="motion"]').isHidden());
    assert.equal(await cue.evaluate((el) => el.getAnimations().length), 0);
    const bounds = await send.boundingBox();
    assert.ok(bounds.y + bounds.height <= page.viewportSize().height);
    await send.click();
    assert.ok(await cue.isHidden());
    const full = trial.locator(".meeting-full");
    assert.equal(await full.isVisible(), width <= 880);
    await press("Google Calendar");
    assert.match(
      await demo.locator(".demo-result:visible").innerText(),
      /Today is ready/,
    );
    assert.ok(await demo.locator(".day-list").isHidden());
    const next = demo.locator(
      width <= 880 ? '[data-action="menu"]' : '.demo-sidebar [data-go="today"]',
    );
    assert.ok(
      await next.evaluate((button) => button === document.activeElement),
    );
    await press("Show hint");
    const tip = demo.locator(".demo-guide");
    await tip.waitFor();
    const center = await next.boundingBox();
    const ring = await tip.locator(".guide-target").boundingBox();
    assert.ok(ring.x <= center.x && ring.y <= center.y);
    assert.ok(
      ring.x + ring.width >= center.x + center.width &&
        ring.y + ring.height >= center.y + center.height,
    );
    await navigate("Today");
    assert.ok(await tip.isHidden());
    const rows = demo.locator("button.day-event");
    assert.equal(await rows.count(), 4);
    const preview = await agendaSnapshot(page.locator(".reel-board"));
    assert.deepEqual(await agendaSnapshot(demo), preview);
    assert.equal(await demo.locator(".day-detail:visible").count(), 4);
    assert.match(
      await demo.locator(".day-heading").innerText(),
      /Google Calendar/,
    );
    await press(/Website launch/);
    const illustration = (locator) =>
      locator.locator(".day-art").evaluate((svg) => svg.innerHTML);
    assert.equal(
      await illustration(demo.locator(".demo-heading:visible")),
      await illustration(rows.first()),
    );
    const guests = demo.locator(".demo-guest:visible");
    assert.equal(await guests.count(), 2);
    assert.match(
      await guests.first().innerText(),
      /Maya Chen[\s\S]*June 10[\s\S]*Maya approved the layout/,
    );
    assert.match(
      await guests.last().innerText(),
      /Daniel Brooks[\s\S]*June 5[\s\S]*Daniel picked frames 8 and 12/,
    );
    await inspect(page, `meeting/guests-${width}`);
    await press("Photo selection.md");
    assert.match(
      await demo.locator(".demo-document:visible mark").innerText(),
      /frames 8 and 12/,
    );
    await press("Go back");
    assert.equal(
      await page.locator(":focus").innerText(),
      "Photo selection.md",
    );
    assert.match(await demo.getByRole("status").innerText(), /Adapt plugin/);
    const pane = await demo
      .locator('[data-step="meeting"]:visible')
      .boundingBox();
    const adapt = await demo
      .getByRole("button", { name: "Adapt plugin" })
      .boundingBox();
    const source = await page.locator(":focus").boundingBox();
    assert.ok(adapt.y >= pane.y && adapt.y + adapt.height <= source.y);
    assert.ok(source.y + source.height <= pane.y + pane.height + 1);
    await press("Homepage sketches.md");
    assert.match(
      await demo.locator(".demo-document:visible").innerText(),
      /May 27/,
    );
    await press("Go back");
    await press("Adapt plugin");
    await press("What I promised each person");
    assert.match(
      await demo.locator(".demo-result:visible").innerText(),
      /I updated Today/,
    );
    await navigate("Today");
    assert.match(await rows.first().innerText(), /Send Maya.*Send Daniel/);
    assert.match(await rows.last().innerText(), /uncoated paper/);
    await press(/Coffee with James/);
    assert.match(
      await demo.getByRole("status").innerText(),
      /applies to every meeting/,
    );
    await press("Go back");
    assert.ok(
      await rows.last().evaluate((el) => el === document.activeElement),
    );
    await navigate("Files");
    await browseMeetingFiles(demo, width);
    await navigate("Today");
    assert.match(await rows.last().innerText(), /uncoated paper/);
    await press("Adapt plugin");
    await press("What we last discussed");
    await navigate("Today");
    assert.match(await rows.last().innerText(), /short first print run/);
    assert.doesNotMatch(await rows.last().innerText(), /uncoated paper/);
    assert.deepEqual(await agendaSnapshot(demo), preview);
    await inspect(page, `meeting/agenda-${width}`);
    await press("Adapt plugin");
    await press("Just the names");
    await navigate("Today");
    assert.equal(await demo.locator(".day-detail:visible").count(), 0);
    if (width > 880) await press("Enter full screen");
    const more = demo
      .locator(".tab-header")
      .getByRole("button", { name: "More actions" });
    await more.click();
    await demo
      .locator(".demo-actions")
      .getByRole("button", { name: "Files" })
      .click();
    assert.ok(await demo.getByRole("searchbox").isVisible());
    await press("Go back");
    assert.ok(await rows.first().isVisible());
    await page.keyboard.press("Escape");
    await trial.locator('[data-action="expand"]:focus').waitFor();
    await press("Enter full screen");
    await demo.getByRole("link", { name: "Download Situate" }).press("Enter");
    await page.waitForURL(origin + "/#download");
    await trial.locator(".meeting-stage > .meeting-demo").waitFor();
    const download = await page.locator("#download").boundingBox();
    assert.ok(download.y >= 0 && download.y < 140);
    await page.setViewportSize(viewport);
    await press("Start over");
    assert.ok(await send.isVisible());
    assert.ok(
      await trial.getByRole("group", { name: "Interactive demo" }).isVisible(),
    );
  }

  async function checkAccountantReply(page, width) {
    const story = page.locator("#story");
    const table = story.getByRole("table", { name: "Trips.xlsx · Leipzig" });
    assert.deepEqual(await table.getByRole("columnheader").allInnerTexts(), [
      "Trip",
      "From",
      "Days",
      "One way",
    ]);
    const scroll = story.getByRole("region", { name: "Trips.xlsx · Leipzig" });
    assert.ok(
      await scroll.evaluate((el) => el.scrollWidth <= el.clientWidth),
      `Trip table overflows at ${width}px`,
    );
    const trips = await table
      .locator("tbody tr")
      .evaluateAll((rows) =>
        rows.map((row) =>
          [...row.cells].map((cell) =>
            cell.textContent.replace(/\s+/g, " ").trim(),
          ),
        ),
      );
    assert.deepEqual(trips, [
      ["12 Mar Site visit", "Berlin", "1", "192 km"],
      ["3–4 Sep Installation", "Dresden", "2", "122 km"],
      ["9–10 Oct Handover", "Berlin", "2", "192 km"],
    ]);
    const days = trips.reduce((sum, trip) => sum + Number(trip[2]), 0);
    const km = trips.reduce((sum, trip) => sum + parseInt(trip[3], 10), 0);
    assert.deepEqual(await table.locator("tfoot tr > *").allInnerTexts(), [
      trips.length + " trips",
      String(days),
      km + " km",
    ]);
    const links = story.locator("a[data-viewer]:visible");
    assert.equal(await links.count(), 3);
    for (const [index, id] of ["inbox", "chat", "draft"].entries()) {
      const opener = links.nth(index);
      const src = "/media/accountant-" + id + ".webp";
      assert.equal(await opener.getAttribute("href"), src);
      await opener.press("Enter");
      const dialog = page.getByRole("dialog");
      const image = dialog.locator("img");
      await image.evaluate((img) => img.decode());
      assert.equal(await image.getAttribute("src"), origin + src);
      assert.equal(
        await image.getAttribute("alt"),
        await story.locator(".story-row img").nth(index).getAttribute("alt"),
      );
      await dialog.locator(".viewer-zoom").press("Enter");
      assert.ok(
        await image.evaluate((img) => img.clientWidth === img.naturalWidth),
      );
      await page.keyboard.press("Escape");
      await page.waitForFunction(
        () => document.documentElement.style.overflow === "",
      );
      assert.ok(
        await opener.evaluate((link) => document.activeElement === link),
      );
      await inspect(page, "accountant-" + id + "/" + width);
    }
  }

  async function checkScrollingReply(page, width) {
    const story = page.locator("#story");
    const stage = story.locator(".story-stage");
    assert.ok(await stage.isHidden());
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await stage.waitFor();
    await story.evaluate((el) => el.scrollIntoView());
    await page.waitForFunction(
      () => document.querySelector(".story-notice").style.opacity === "1",
    );
    assert.match(
      await stage.locator(".story-notice").innerText(),
      /Alex Lee[\s\S]*Your 2025 tax return/,
    );
    await stage
      .locator("img")
      .evaluateAll((images) => Promise.all(images.map((img) => img.decode())));

    const [opening, request, work, table, receipts, draft] =
      await story.evaluate((el) => {
        const stage = el.querySelector(".story-stage").getBoundingClientRect();
        const stacked =
          el.querySelector("h2").getBoundingClientRect().top >= stage.bottom;
        const readingLine = stacked
          ? (stage.bottom + innerHeight) / 2
          : (stage.top + stage.bottom) / 2;
        return [
          ".story-opening .story-copy",
          ".story-request",
          ".story-work h3",
          "table",
          ".story-work p:last-child",
          ".story-row:last-child",
        ].map((selector) => {
          const rect = el.querySelector(selector).getBoundingClientRect();
          return scrollY + rect.top + rect.height / 2 - readingLine;
        });
      });
    const readAt = (top) =>
      page.evaluate(async (y) => {
        scrollTo(0, y);
        await new Promise((resolve) => {
          requestAnimationFrame(() => requestAnimationFrame(resolve));
        });
      }, top);
    const opacity = (selector) =>
      stage
        .locator(selector)
        .evaluate((el) => Number(getComputedStyle(el).opacity));
    const typed = stage.locator(".story-typed");
    const reply = stage.locator(".story-reply");
    const typing = request + (work - request) / 3;
    await readAt((opening + request) / 2);
    assert.equal(await opacity(".mail-in"), 1);
    assert.equal(await opacity(".story-app"), 0);
    await readAt(typing);
    assert.equal(await opacity(".story-app"), 1);
    assert.ok((await opacity(".mail-in")) > 0);
    const prefix = await typed.textContent();
    assert.match(prefix, /^My accountant/);
    assert.doesNotMatch(prefix, /draft reply/);

    await readAt(table);
    assert.equal(
      "“" + (await typed.textContent()) + "”",
      await story.locator("blockquote").innerText(),
    );
    assert.match(
      await stage.locator(".story-jobs").innerText(),
      /Alex Lee’s email[\s\S]*calendar[\s\S]*notes[\s\S]*one-way distances[\s\S]*Trips\.xlsx/,
    );
    assert.ok(await reply.isHidden());
    await readAt(receipts + (draft - receipts) / 4);
    assert.match(await reply.innerText(), /Nothing was sent/);
    assert.doesNotMatch(await reply.innerText(), /Hotel Linden/);
    assert.ok(
      await reply.evaluate((el) => {
        const frame = el.closest(".story-thread").getBoundingClientRect();
        const lastLine = el.getBoundingClientRect().bottom;
        return lastLine > frame.top && lastLine <= frame.bottom;
      }),
    );
    assert.equal(await opacity(".mail-out"), 0);
    await readAt(draft);
    assert.equal(await opacity(".mail-out"), 1);
    assert.match(
      await reply.innerText(),
      /Trips\.xlsx[\s\S]*March-parking\.pdf[\s\S]*September-hotel\.pdf[\s\S]*9 October invoice/,
    );
    await readAt(typing);
    assert.equal(await typed.textContent(), prefix);
    assert.ok(await reply.isHidden());
    assert.equal(await opacity(".mail-out"), 0);
    await checkAccountantReply(page, width);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await stage.waitFor({ state: "hidden" });
    assert.equal(await story.locator(".screen-link:visible").count(), 3);
  }

  async function checkExampleGuides(page) {
    for (const [section, guide, title] of [
      ["dashboard", "build-a-personal-dashboard", "Build a personal dashboard"],
      [
        "briefing",
        "build-a-morning-email-briefing",
        "Build a morning briefing for your inbox",
      ],
    ]) {
      await page.locator(`#${section} .guide-link`).press("Enter");
      await page.waitForURL(`${origin}/guides/${guide}.html`);
      assert.equal(await page.locator("h1").innerText(), title);
      await page.goBack();
    }
    await page.locator("#space summary").press("Enter");
    await page.locator("#review").press("Enter");
    await page.waitForURL(
      origin + "/guides/build-a-weekly-review.html#sample-notes",
    );
    await inspect(page, "weekly review");
    assert.ok(await page.locator("#sample-notes").isVisible());
    await downloadSamples(page, page.locator(".guide-prose a[download]"));
    await page.locator(".nav-action").press("Enter");
    await page.waitForURL(origin + "/#download");
  }

  async function downloadSamples(page, samples) {
    assert.equal(await samples.count(), 2);
    for (const link of await samples.all()) {
      const [download] = await Promise.all([
        page.waitForEvent("download"),
        link.press("Enter"),
      ]);
      assert.equal(
        download.suggestedFilename(),
        await link.getAttribute("download"),
      );
      const path = await link.getAttribute("href");
      assert.equal(
        await readFile(await download.path(), "utf8"),
        await readFile(new URL("." + path, import.meta.url), "utf8"),
      );
    }
  }

  async function inspectMotion(page) {
    assert.equal(await page.locator(".motion, .motion-dock").count(), 0);
  }

  async function inspectHeader(page) {
    const layout = await page.evaluate(() => {
      const header = document.querySelector(".header").getBoundingClientRect();
      const controls = [
        ...document.querySelectorAll(
          ".header .wordmark, .desktop-nav a, .nav-action, .mobile-menu summary",
        ),
      ]
        .map((element) => ({
          label: element.textContent.trim() || "Situate",
          rect: element.getBoundingClientRect().toJSON(),
          clipped: element.scrollWidth > element.clientWidth,
        }))
        .filter(({ rect }) => rect.width > 0);
      return { header: header.toJSON(), controls, width: innerWidth };
    });
    assert.equal(layout.header.x, 0);
    assert.equal(layout.header.width, layout.width);
    for (const [index, control] of layout.controls.entries()) {
      const { rect, label } = control;
      assert.ok(rect.width >= 44 && rect.height >= 44, label);
      assert.ok(rect.x >= 0 && rect.right <= layout.width, label);
      assert.ok(
        rect.y >= layout.header.y && rect.bottom <= layout.header.bottom,
        label,
      );
      assert.ok(!control.clipped, label);
      if (index > 0)
        assert.ok(layout.controls[index - 1].rect.right <= rect.left, label);
    }
  }

  async function resizeAcrossNavigationBreakpoint(page, size) {
    await page.evaluate(() => {
      window.__navigationBreakpointChanged = false;
      matchMedia("(max-width: 900px)").addEventListener(
        "change",
        () => {
          window.__navigationBreakpointChanged = true;
        },
        { once: true },
      );
    });
    await page.setViewportSize(size);
    await page.waitForFunction(() => window.__navigationBreakpointChanged);
  }

  async function inspectNavigation(page, size, delayMobileChange = false) {
    if (delayMobileChange) {
      await page.addInitScript(() => {
        const nativeMatchMedia = window.matchMedia.bind(window);
        window.matchMedia = (query) => {
          const media = nativeMatchMedia(query);
          if (query !== "(max-width: 900px)") return media;
          const addEventListener = media.addEventListener.bind(media);
          media.addEventListener = (type, listener, options) =>
            addEventListener(
              type,
              (event) => {
                if (event.matches)
                  window.deliverMobileChange = () =>
                    listener.call(media, event);
                else listener.call(media, event);
              },
              options,
            );
          return media;
        };
      });
    }
    await page.goto(origin + "/");
    await inspectHeader(page);
    const menu = page.locator(".mobile-menu");
    const toggle = menu.locator("summary");
    const links = menu.locator("nav");
    const labels = navigationLabels;
    assert.deepEqual(
      await page.locator(".desktop-nav a").allTextContents(),
      labels,
    );
    assert.deepEqual(await links.locator("a").allTextContents(), labels);
    assert.equal(
      await page
        .locator('.desktop-nav a[href="/"]')
        .getAttribute("aria-current"),
      "page",
    );
    assert.equal(
      (await page.locator(".nav-action").innerText()).replace(/\s+/g, " "),
      size.width > 900 ? "Download ↓" : "Download",
    );
    if (size.width > 900) {
      assert.ok(await menu.isHidden());
      assert.ok(await page.locator(".desktop-nav").isVisible());
      const principles = page.locator(
        '.desktop-nav a[href="/principles.html"]',
      );
      await principles.click();
      await page.waitForURL(origin + "/principles.html");
      assert.equal(await principles.getAttribute("aria-current"), "page");
      checks += 1;
      return;
    }
    assert.ok(await links.isHidden());
    assert.equal(await toggle.innerText(), "Menu");
    const hero = await page.locator(".hero").boundingBox();
    await toggle.focus();
    await page.keyboard.press("Enter");
    assert.ok(await links.isVisible());
    assert.equal(await toggle.innerText(), "Close");
    assert.deepEqual(await page.locator(".hero").boundingBox(), hero);
    const panel = await links.boundingBox();
    assert.equal(panel.x, 0);
    assert.equal(panel.width, size.width);
    assert.ok(
      panel.height >= labels.length * 44 &&
        panel.height <= labels.length * 48 + 32,
    );
    assert.ok(panel.y + panel.height <= size.height);
    const typography = await links.locator("a").evaluateAll((anchors) =>
      anchors.map((anchor) => ({
        height: anchor.getBoundingClientRect().height,
        fontSize: getComputedStyle(anchor).fontSize,
        fontFamily: getComputedStyle(anchor).fontFamily,
        headerFontFamily: getComputedStyle(anchor.closest(".header"))
          .fontFamily,
      })),
    );
    for (const link of typography) {
      assert.ok(link.height >= 44);
      assert.equal(link.fontSize, "18px");
      assert.equal(link.fontFamily, link.headerFontFamily);
    }
    await page.keyboard.press("Tab");
    assert.equal(await page.locator(":focus").getAttribute("href"), "/");
    await page.keyboard.press("Tab");
    assert.equal(
      await page.locator(":focus").getAttribute("href"),
      engineeringIndex,
    );
    await page.keyboard.press("Tab");
    assert.equal(
      await page.locator(":focus").getAttribute("href"),
      "/principles.html",
    );
    await page.screenshot({
      path: join(proofs, `landing-menu-open-${size.width}.png`),
    });
    await page.keyboard.press("Escape");
    assert.ok(await links.isHidden());
    assert.ok(
      await toggle.evaluate((element) => element === document.activeElement),
    );
    await toggle.click();
    await page.mouse.click(size.width / 2, panel.y + panel.height + 20);
    assert.ok(await links.isHidden());
    await toggle.click();
    for (let index = 0; index <= (await links.locator("a").count()); index++)
      await page.keyboard.press("Tab");
    assert.ok(await links.isHidden());
    await toggle.click();
    await page.locator(".nav-action").click();
    assert.ok(await links.isHidden());
    assert.equal(new URL(page.url()).hash, "#download");
    assert.ok(
      await page
        .locator("#download")
        .evaluate(
          (element) =>
            element === document.activeElement &&
            element.getBoundingClientRect().top >=
              document.querySelector(".header").getBoundingClientRect().bottom,
        ),
    );
    await toggle.click();
    await menu.locator('a[href="/principles.html"]').focus();
    await resizeAcrossNavigationBreakpoint(page, { width: 1280, height: 800 });
    await page.waitForFunction(() =>
      document.activeElement.closest(".desktop-nav"),
    );
    assert.ok(await menu.isHidden());
    assert.ok(!(await menu.evaluate((element) => element.open)));
    if (delayMobileChange) await page.setViewportSize(size);
    else await resizeAcrossNavigationBreakpoint(page, size);
    await page.waitForFunction(
      () =>
        document.activeElement ===
        document.querySelector(".mobile-menu summary"),
    );
    assert.ok(await links.isHidden());
    await page.keyboard.press("Space");
    assert.ok(await links.isVisible());
    await page.keyboard.press("Tab");
    if (delayMobileChange) {
      await page.waitForFunction(() => window.deliverMobileChange);
      await page.evaluate(() => window.deliverMobileChange());
      assert.ok(await links.isVisible());
    }
    assert.equal(await page.locator(":focus").getAttribute("href"), "/");
    await page.keyboard.press("Tab");
    assert.equal(
      await page.locator(":focus").getAttribute("href"),
      engineeringIndex,
    );
    await page.keyboard.press("Tab");
    const principles = menu.locator('a[href="/principles.html"]');
    assert.ok(
      await principles.evaluate(
        (element) => element === document.activeElement,
      ),
    );
    await page.keyboard.press("Enter");
    await page.waitForURL(origin + "/principles.html");
    assert.equal(await principles.getAttribute("aria-current"), "page");
    assert.ok(!(await menu.evaluate((element) => element.open)));
    checks += 1;
  }

  async function inspectBlog() {
    for (const width of [320, 1280]) {
      const page = await browser.newPage({
        viewport: { width, height: 800 },
        javaScriptEnabled: width > 320,
      });
      try {
        await page.goto(origin);
        if (width === 320)
          await page.locator(".mobile-menu summary").press("Enter");
        const nav = page.locator(
          width === 320 ? ".mobile-menu nav" : ".desktop-nav",
        );
        await nav.getByRole("link", { name: "Blog" }).press("Enter");
        await page.waitForURL(origin + "/blog/");
        await inspect(page, `blog/${width}`);
        const first = page.locator(".feed h2 a").first();
        const title = await first.innerText();
        await first.press("Enter");
        await page.waitForSelector(".post-header");
        await inspect(page, `post/${width}`);
        assert.equal(await page.locator("h1").innerText(), title);
        const author = page.locator('.byline a[rel="author"]');
        const profile = await author.getAttribute("href");
        await author.click();
        await page.waitForURL(origin + profile);
        await inspect(page, `author/${width}`);
        assert.equal(
          await page.locator(".archive h2 a").first().innerText(),
          title,
        );
        await page.locator(".all-posts").press("Enter");
        await page.waitForURL(origin + "/blog/");
      } finally {
        await page.close();
      }
    }
  }

  async function inspectNavigationLayout() {
    for (const size of [
      { width: 1440, height: 900 },
      { width: 1024, height: 768 },
      { width: 960, height: 768 },
      { width: 901, height: 768 },
      { width: 900, height: 768 },
      { width: 768, height: 1024 },
      { width: 390, height: 844 },
      { width: 320, height: 740 },
      { width: 844, height: 390 },
      { width: 568, height: 320 },
      { width: 720, height: 450, deviceScaleFactor: 2 },
      { width: 320, height: 740, javaScriptEnabled: false },
    ]) {
      const context = await browser.newContext({
        viewport: { width: size.width, height: size.height },
        reducedMotion: "reduce",
        deviceScaleFactor: size.deviceScaleFactor || 1,
        javaScriptEnabled: size.javaScriptEnabled !== false,
      });
      try {
        const page = await context.newPage();
        const errors = [];
        page.on("pageerror", (error) => errors.push(error.message));
        await page.goto(origin + "/principles.html");
        await inspectHeader(page);
        assert.ok(
          await page.evaluate(
            () => document.documentElement.scrollWidth <= innerWidth,
          ),
        );
        const mobile = size.width <= 900;
        const nav = page.locator(mobile ? ".mobile-menu nav" : ".desktop-nav");
        if (mobile) {
          await page.locator(".mobile-menu summary").focus();
          await page.keyboard.press("Enter");
          if (size.javaScriptEnabled === false) await inspectHeader(page);
          const box = await nav.boundingBox();
          assert.equal(box.x, 0);
          assert.equal(box.width, size.width);
          assert.ok(box.y + box.height <= size.height);
        } else {
          await page.locator(".header .wordmark").focus();
        }
        for (const label of navigationLabels) {
          await page.keyboard.press("Tab");
          assert.equal(await page.locator(":focus").innerText(), label);
          assert.ok(
            await page.locator(":focus").evaluate((element) => {
              const rect = element.getBoundingClientRect();
              const panel = element.closest("nav").getBoundingClientRect();
              return (
                rect.top >= panel.top &&
                rect.bottom <= panel.bottom &&
                rect.left >= panel.left &&
                rect.right <= panel.right &&
                element.scrollWidth <= element.clientWidth &&
                getComputedStyle(element).outlineStyle !== "none"
              );
            }),
            label,
          );
        }
        assert.equal(await page.evaluate(() => scrollY), 0);
        const name = `navigation-five-links-${size.width}x${size.height}${
          size.javaScriptEnabled === false ? "-no-js" : ""
        }`;
        await page.screenshot({ path: join(proofs, `${name}.png`) });
        if (mobile && size.javaScriptEnabled !== false) {
          await page.setViewportSize({ width: 1280, height: 800 });
          await page.waitForFunction(() =>
            document.activeElement.closest(".desktop-nav"),
          );
          assert.equal(
            await page.locator(":focus").innerText(),
            navigationLabels.at(-1),
          );
          await page.setViewportSize({
            width: size.width,
            height: size.height,
          });
          await page.waitForFunction(
            () =>
              document.activeElement ===
              document.querySelector(".mobile-menu summary"),
          );
          assert.ok(await nav.isHidden());
          await page.keyboard.press("Enter");
          await page.keyboard.press("Escape");
          assert.ok(await nav.isHidden());
        } else if (mobile) {
          await page.locator(".mobile-menu summary").click();
          assert.ok(await nav.isHidden());
        } else {
          await page.keyboard.press("Tab");
          assert.ok(
            await page
              .locator(".nav-action")
              .evaluate((element) => element === document.activeElement),
          );
        }
        assert.deepEqual(errors, []);
        checks += 1;
      } finally {
        await context.close();
      }
    }
  }

  try {
    browser = await chromium.launch({
      channel: (process.env.WEBSITE_BROWSER_CHANNEL ?? "chrome") || undefined,
      headless: true,
    });
    for (const size of [
      { width: 1440, height: 900 },
      { width: 1280, height: 800 },
      { width: 960, height: 800 },
      { width: 768, height: 1024 },
      { width: 390, height: 844 },
      { width: 320, height: 740 },
    ]) {
      const context = await browser.newContext({
        viewport: size,
        reducedMotion: "reduce",
      });
      const route = "/";
      const page = await context.newPage();
      const failures = [];
      page.on("pageerror", (error) => failures.push(error.message));
      page.on("response", (response) => {
        if (
          response.status() >= 400 &&
          !(
            response.status() === 404 &&
            [
              "/releases/current/download.json",
              "/releases/windows/current/download.json",
            ].some((path) => response.url() === origin + path)
          )
        )
          failures.push(`${response.status()} ${response.url()}`);
      });
      page.on("request", (request) =>
        assert.ok(request.url().startsWith(origin), request.url()),
      );
      await page.goto(origin + route);
      await inspect(page, route);
      await inspectHero(page);
      await inspectMotion(page);
      await page.locator(".hero").screenshot({
        path: join(proofs, `landing-hero-${size.width}.png`),
      });
      await page.evaluate(() => scrollTo(0, 0));
      await page.screenshot({
        path: join(proofs, `landing-${size.width}.png`),
        fullPage: true,
      });
      await page.keyboard.press("Tab");
      assert.ok(
        await page
          .locator(".skip")
          .evaluate((element) => element === document.activeElement),
      );
      await page.keyboard.press("Enter");
      await page.waitForTimeout(50);
      await inspect(page, route);
      assert.equal(
        await page.evaluate(
          () =>
            document
              .getAnimations()
              .filter((animation) => animation.playState === "running").length,
        ),
        0,
      );
      await page.evaluate(() => scrollTo(0, document.body.scrollHeight));
      await inspect(page, route);
      const downloadLink = page.locator(".nav-action");
      await downloadLink.focus();
      await page.keyboard.press("Enter");
      await page.waitForFunction(() => location.hash === "#download");
      assert.ok(
        await page
          .getByRole("heading", { name: "Download Situate." })
          .isVisible(),
      );
      assert.equal(
        await page
          .locator('#download .download-button[aria-disabled="true"]')
          .count(),
        1,
      );
      const location = page.url();
      await page
        .locator('.download-button[data-platform="macos"]')
        .evaluate((element) => element.click());
      assert.equal(page.url(), location);
      assert.ok(await page.locator(".screen-viewer").isHidden());
      await page.screenshot({
        path: join(proofs, `landing-downloads-${size.width}.png`),
      });
      checks += 1;
      assert.equal(
        await page
          .locator("#try + #questions + #plugins + #story + #download")
          .count(),
        1,
      );
      assert.equal(await page.locator("[data-download-platform]").count(), 5);
      assert.equal(
        await page
          .locator(".download-options img, .download-options svg")
          .count(),
        0,
      );
      assert.equal(await page.locator(".platform-credits").count(), 0);
      await inspectNavigation(page, size);
      assert.deepEqual(failures, [], route);
      await page.close();
      await context.close();
    }
    {
      const size = { width: 390, height: 844 };
      const context = await browser.newContext({
        viewport: size,
        reducedMotion: "reduce",
      });
      try {
        await inspectNavigation(await context.newPage(), size, true);
      } finally {
        await context.close();
      }
    }
    {
      const context = await browser.newContext({
        viewport: { width: 1440, height: 900 },
      });
      const page = await context.newPage();
      const errors = [];
      page.on("pageerror", (error) => errors.push(error.message));
      await checkHeroPlayback(page);
      await inspectMotion(page);
      await page.screenshot({ path: join(proofs, "landing-settled.png") });
      await checkMeetingChats(page);
      await page.emulateMedia({ reducedMotion: "no-preference" });
      await page.locator("html.motion-still").waitFor({ state: "detached" });
      await checkBriefingPlayback(page);
      assert.deepEqual(errors, [], "landing");
      await context.close();
      checks += 1;
    }
    {
      const context = await browser.newContext({
        viewport: { width: 390, height: 780 },
      });
      await checkHeroPlayback(await context.newPage(), true);
      await context.close();
    }
    {
      const context = await browser.newContext({
        viewport: { width: 1440, height: 900 },
      });
      const page = await context.newPage();
      await page.goto(`${origin}/`, { waitUntil: "networkidle" });
      await page.reload({ waitUntil: "networkidle" });
      for (let cycle = 0; cycle < 2; cycle += 1) {
        await page.emulateMedia({ reducedMotion: "reduce" });
        await page.locator("html.motion-still").waitFor();
        await inspectAgenda(page);
        assert.ok(await page.locator("html.motion-still").count());
        await page.emulateMedia({ reducedMotion: "no-preference" });
        await page.locator("html.motion-still").waitFor({ state: "detached" });
        assert.equal(await page.locator("html.motion-still").count(), 0);
        await inspectAgenda(page);
      }
      await context.close();
      checks += 1;
    }
    for (const width of [1440, 768, 390, 320]) {
      const context = await browser.newContext({
        viewport: { width, height: 900 },
        reducedMotion: "reduce",
      });
      const page = await context.newPage();
      await page.goto(`${origin}/`);
      await inspectHero(page);
      await followSourceLink(page);
      await page.locator(".more").screenshot({
        path: join(proofs, `landing-benefits-${width}.png`),
      });
      await page.locator(".overview-link").focus();
      assert.ok(
        await page
          .locator(".overview-link")
          .evaluate(
            (element) => getComputedStyle(element).outlineStyle !== "none",
          ),
      );
      await page.keyboard.press("Enter");
      await page.waitForURL(`${origin}/principles.html`);
      await page.goBack();
      await page.waitForURL(`${origin}/`);
      await page.locator(".hero-actions .button").focus();
      await page.keyboard.press("Enter");
      await page.waitForURL(origin + "/#download");
      await page.locator(".hero-actions .subtle-link").press("Enter");
      await page.waitForURL(origin + "/#try");
      await tryMeetingDemo(page, width);
      await page.locator('.hero-choices a[href="#plugins"]').press("Enter");
      await page.waitForURL(origin + "/#plugins");
      await checkHikingDashboard(page);
      await checkMorningBriefing(page, width);
      await page.locator('.hero-access a[href="#questions"]').press("Enter");
      await page.waitForURL(origin + "/#questions");
      for (const target of ["#try", "#download"]) {
        await page.locator(`.setup-options a[href="${target}"]`).press("Enter");
        await page.waitForURL(origin + "/" + target);
        await page.goBack();
        await page.waitForURL(origin + "/#questions");
      }
      await checkAccountantReply(page, width);
      if (width === 1440 || width === 390)
        await checkScrollingReply(page, width);
      const opener = page.locator('#story .story-row a[data-open="Chat"]');
      await opener.click();
      const dialog = page.getByRole("dialog");
      assert.ok(await dialog.isVisible());
      assert.match(
        await dialog.locator("h2").innerText(),
        /Your conversation with Situate/,
      );
      assert.equal(
        await dialog.locator("img").getAttribute("src"),
        await opener.locator("img").evaluate((image) => image.currentSrc),
      );
      const closeAlignment = await page
        .locator(".viewer-close")
        .evaluate((button) => {
          const centerY = (element) => {
            const rect = element.getBoundingClientRect();
            return rect.y + rect.height / 2;
          };
          return ["span", "svg"].map((selector) =>
            Math.abs(centerY(button.querySelector(selector)) - centerY(button)),
          );
        });
      assert.ok(
        closeAlignment.every((offset) => offset < 1),
        `close alignment at ${width}px`,
      );
      assert.ok(
        await page
          .locator(".viewer-close")
          .evaluate((element) => element === document.activeElement),
      );
      assert.equal(
        await page.evaluate(() => document.documentElement.style.overflow),
        "hidden",
      );
      for (let index = 0; index < 6; index++) {
        await page.keyboard.press("Tab");
        assert.ok(
          await page.evaluate(
            () =>
              !document.hasFocus() ||
              !!document.activeElement.closest("dialog"),
          ),
        );
      }
      await page.locator(".viewer-zoom").click();
      assert.equal(
        await page.locator(".viewer-zoom").getAttribute("aria-pressed"),
        "true",
      );
      assert.ok(
        await page
          .locator(".viewer-canvas")
          .evaluate(
            (element) =>
              element.scrollWidth > element.clientWidth ||
              element.scrollHeight > element.clientHeight,
          ),
      );
      assert.ok(
        await dialog.evaluate(
          (element) =>
            element.querySelector(".viewer-canvas").getBoundingClientRect()
              .bottom <= element.getBoundingClientRect().bottom,
        ),
      );
      await page.locator(".viewer-zoom").click();
      assert.equal(
        await page.locator(".viewer-zoom").getAttribute("aria-pressed"),
        "false",
      );
      await page.screenshot({
        path: join(proofs, `landing-viewer-${width}.png`),
      });
      await page.keyboard.press("Escape");
      await page.waitForFunction(
        () => document.documentElement.style.overflow === "",
      );
      assert.ok(await dialog.isHidden());
      assert.ok(
        await opener.evaluate((element) => element === document.activeElement),
      );
      assert.equal(
        await page.evaluate(() => document.documentElement.style.overflow),
        "",
      );
      await checkExampleGuides(page);
      const funding = page
        .locator(".faq details")
        .filter({ hasText: "How do you plan to make money?" });
      assert.equal(
        await funding.locator("a").getAttribute("href"),
        "/principles.html#sync",
      );
      for (const detail of await page.locator(".faq details").all()) {
        await detail.locator("summary").focus();
        await page.keyboard.press("Enter");
        assert.ok(await detail.evaluate((element) => element.open));
        assert.ok(await detail.locator("p").first().isVisible());
        await inspect(page, `landing/questions-${width}`);
        await page.keyboard.press("Enter");
        assert.ok(!(await detail.evaluate((element) => element.open)));
      }
      await context.close();
      checks += 1;
    }
    for (const width of [1440, 390, 320]) {
      const context = await browser.newContext({
        viewport: { width, height: 844 },
      });
      await context.addInitScript(() => {
        sessionStorage.setItem("situate.motion-paused", "true");
      });
      const page = await context.newPage();
      const errors = [];
      page.on("pageerror", (error) => errors.push(error.message));
      await page.goto(origin);
      await inspectMotion(page);
      assert.equal(await page.locator("html.motion-still").count(), 0);
      const headerBoxes = () =>
        page.evaluate(() =>
          [".wordmark", "nav", ".nav-action"].map((selector) =>
            document
              .querySelector(`.header ${selector}`)
              .getBoundingClientRect()
              .toJSON(),
          ),
        );
      const homeHeader = await headerBoxes();
      await page.screenshot({
        path: join(proofs, `landing-viewport-${width}.png`),
      });
      await page.locator('.site-footer a[href="/privacy.html"]').click();
      await inspectMotion(page);
      assert.deepEqual(await headerBoxes(), homeHeader);
      await page.locator(".header .wordmark").click();
      await inspectMotion(page);
      assert.equal(await page.locator("html.motion-still").count(), 0);
      assert.deepEqual(await headerBoxes(), homeHeader);
      assert.deepEqual(errors, []);
      await context.close();
      checks += 1;
    }
    {
      const context = await browser.newContext({
        javaScriptEnabled: false,
        viewport: { width: 390, height: 844 },
      });
      const page = await context.newPage();
      await page.goto(`${origin}/`);
      await inspect(page, `no-js/landing`);
      await inspectMotion(page);
      await inspectHero(page, true);
      await followSourceLink(page);
      await page.locator(".mobile-menu summary").focus();
      await page.keyboard.press("Space");
      assert.equal(
        await page.locator(".mobile-menu summary").innerText(),
        "Close",
      );
      await page.keyboard.press("Tab");
      assert.equal(await page.locator(":focus").getAttribute("href"), "/");
      await page.keyboard.press("Tab");
      assert.equal(
        await page.locator(":focus").getAttribute("href"),
        engineeringIndex,
      );
      await page.keyboard.press("Tab");
      await page.keyboard.press("Enter");
      await page.waitForURL(origin + "/principles.html");
      await page.locator(".header .wordmark").click();
      await page.waitForURL(origin + "/");
      assert.equal(await page.locator(".platform-credits").count(), 0);
      const story = page.locator("#story");
      assert.ok(await story.locator(".story-stage").isHidden());
      assert.ok(
        await story
          .getByRole("table")
          .getByRole("cell", { name: "506 km" })
          .isVisible(),
      );
      assert.equal(await story.getByRole("blockquote").count(), 1);
      assert.deepEqual(
        await story
          .locator("a[data-viewer]:visible")
          .evaluateAll((links) =>
            links.map((link) => link.getAttribute("href")),
          ),
        [
          "/media/accountant-inbox.webp",
          "/media/accountant-chat.webp",
          "/media/accountant-draft.webp",
        ],
      );
      assert.equal(
        await page.locator(".hero-stage a").getAttribute("href"),
        "/media/projects.webp",
      );
      await checkHikingDashboard(page);
      assert.ok(await page.locator(".briefing-run").isHidden());
      assert.ok(await page.locator(".briefing-controls").isHidden());
      assert.match(
        await page.locator(".briefing").innerText(),
        /Every day at 8:00 AM[\s\S]*Suggested replies[\s\S]*Peakline Solar/,
      );
      assert.ok(await page.locator(".meeting-demo").isHidden());
      const example = page.locator(".demo-static");
      assert.match(await example.innerText(), /Website launch/);
      const notes = example.locator("details");
      assert.equal(await notes.count(), 2);
      for (const note of await notes.all()) {
        await note.locator("summary").press("Enter");
        assert.ok(await note.locator("p").isVisible());
      }
      assert.equal(await page.locator("#try a[download]").count(), 0);
      assert.equal(await story.locator("a[download]").count(), 0);
      await page.locator(".nav-action").click();
      assert.equal(new URL(page.url()).hash, "#download");
      assert.equal(
        await page
          .locator('#download .download-button[aria-disabled="true"]')
          .count(),
        1,
      );
      assert.ok(await page.locator("#load-platform-waitlist").isHidden());
      assert.ok(
        await page.locator("#platform-waitlist a[href^='mailto:']").isVisible(),
      );
      await page.locator(".faq summary").first().click();
      assert.ok(
        await page
          .locator(".faq details")
          .first()
          .evaluate((element) => element.open),
      );
      await checkExampleGuides(page);
      for (const id of [
        "plugins",
        "dashboard",
        "briefing",
        "space",
        "choices",
        "review",
        "delivery",
      ]) {
        await page.goto(`${origin}/product.html#${id}`);
        await page.waitForURL(`${origin}/#${id}`);
        await page.locator("#" + id).waitFor({ state: "visible" });
      }
      await context.close();
    }
    await inspectNavigationLayout();
    await inspectBlog();
    await checkEngineering(browser, origin, inspect);
    await checkPrinciples(browser, origin, inspect);
    await checkWaitlist(browser, origin, proofs);
    await checkDownload(browser, origin, proofs);
    await checkAnalytics(browser, origin, proofs);
    console.log(`${checks} browser checks passed. Screenshots: ${proofs}`);
  } finally {
    await browser?.close();
    await new Promise((done) => {
      server.close(done);
      server.closeAllConnections();
    });
  }

  await checkLegal();
});
