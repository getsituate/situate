import { expect, test, type Page } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function expectGuideImages(page: Page, language: "en" | "de") {
  for (const topic of ["overview", "recovery"]) {
    const image = page.locator(
      `.guide-view img[src$="/sync-${topic}-${language}.webp"]`,
    );
    await image.scrollIntoViewIfNeeded();
    await expect
      .poll(() =>
        image.evaluate(
          (img: HTMLImageElement) =>
            img.complete &&
            img.naturalWidth > 0 &&
            img.getBoundingClientRect().right <= window.innerWidth,
        ),
      )
      .toBe(true);
  }
}

async function openSynchronization(page: Page, compact = false) {
  await page.setViewportSize(
    compact ? { width: 390, height: 720 } : { width: 1280, height: 800 },
  );
  await workspaceFixture(
    page,
    shellState,
    compact
      ? {
          localization: {
            language: "de",
            formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
            writable: true,
          },
        }
      : undefined,
  );
  await page.addInitScript(
    (address) => {
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status: "linked",
        transfer: null,
      }));
      Reflect.set(
        window,
        "__syncRuntimeInvoke",
        ({ scope }: { scope: string }) => ({
          scope,
          status: {
            bindingId: "209b77ce-c741-441b-901a-403ae2144d1f",
            phase: "quiet",
            checkId: null,
            lastIntegratedAt: 1765207680000,
            knownPending: false,
          },
        }),
      );
      Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
        kind: "savedAccounts",
        emails: [address],
      }));
      Reflect.set(
        window,
        "__syncManagementInvoke",
        ({ request }: { request: { action: string } }) => {
          if (request.action === "lookup") return { kind: "idle" };
          throw new Error("Unexpected copy change");
        },
      );
      Reflect.set(window, "__syncReplacementInvoke", () => ({ kind: "ready" }));
      Reflect.set(window, "__syncPairingInvoke", () => ({
        kind: "references",
        copy: "f73f286f-a4c5-4470-9c94-4aae1c3d77ff",
        device: "c1c6bda8-965d-4c85-8113-f11f88ba8707",
      }));
    },
    compact
      ? "a.long.address.for.personal.projects.and.reading.notes@example.test"
      : "garden@example.test",
  );
  await page.goto("/");
  if (compact) await button(page, "Navigation öffnen").click();
  await button(page, compact ? "Einstellungen" : "Settings").click();
  await button(page, compact ? "Synchronisierung" : "Synchronization").click();
}

test("synchronization settings group actions and link device help to the local guide @visual-desktop", async ({
  page,
  visual,
}) => {
  await openSynchronization(page);
  const settings = page.locator(".sync-settings");
  await expect(settings.getByRole("heading", { level: 3 })).toHaveText([
    "Up to date",
    "Connect another device",
    "Recovery key",
    "Online copy",
  ]);
  await expect(settings.locator(".sync-time")).toContainText("Last synced");
  await expect(settings.locator(".sync-time time")).toBeVisible();
  await expect(button(page, "Replace recovery key")).toBeVisible();
  await expect(button(page, "Manage synced copy")).toHaveCount(0);
  await expect(button(page, "Manage account")).toHaveCount(0);
  await expect(button(page, "Remove access for Home Mac")).toHaveCount(0);
  await expect(button(page, "Delete online copy")).toBeVisible();
  await expect(button(page, "Restart sync from a local copy")).toHaveCount(0);
  await expect(
    settings
      .locator(".sync-status-card")
      .getByText("garden@example.test", { exact: true }),
  ).toBeVisible();
  await visual.capture("sync.settings");

  const activity = button(page, "How synchronization works");
  await activity.press("Enter");
  const help = page.getByRole("dialog", { name: "How synchronization works" });
  await expect(help).toContainText("syncs automatically");
  await expect(help).not.toContainText("garden@example.test");
  await page.keyboard.press("Escape");

  const info = button(page, "How to connect another device");
  const explanation = page.getByText(
    /On the new device, choose “Bring a workspace from sync”/,
  );
  await expect(explanation).toBeHidden();
  await info.focus();
  await page.keyboard.press("Enter");
  const popover = page.getByRole("dialog", {
    name: "How to connect another device",
  });
  const read = popover.getByRole("button", { name: "Read the user guide" });
  await expect(explanation).toBeVisible();
  await expect(popover).toContainText("garden@example.test");
  await expect(popover).toContainText("codes match");
  await expect(read).toBeFocused();
  await visual.capture("sync.settings-device-help");
  await page.keyboard.press("Escape");
  await expect(popover).toBeHidden();
  await expect(info).toBeFocused();
  await page.keyboard.press("Enter");
  await read.press("Enter");

  const guide = page.locator(".guide-view");
  await expect(
    guide.getByRole("heading", {
      name: "Synchronize a workspace",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    guide.getByRole("heading", {
      name: "Open the workspace on another device",
      exact: true,
    }),
  ).toBeInViewport();
  await expectGuideImages(page, "en");
  await button(page, "Back in this pane").click();
  await expect(info).toBeVisible();
  await expect(info).toHaveAttribute("aria-expanded", "false");
  await expect(button(page, "Review device requests")).toBeVisible();
});

test("synchronization settings reflow and open the German recovery guide", async ({
  page,
}) => {
  await openSynchronization(page, true);
  const settings = page.locator(".sync-settings");
  await expect(
    settings.getByRole("heading", { name: "Online-Kopie" }),
  ).toBeVisible();
  await page.setViewportSize({ width: 320, height: 720 });
  await expect(settings.locator(".sync-status-card bdi")).toHaveText(
    "a.long.address.for.personal.projects.and.reading.notes@example.test",
  );
  await expect
    .poll(() =>
      settings.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    )
    .toBe(true);
  await expect(button(page, "Online-Kopie löschen")).toBeVisible();
  await button(page, "Wozu der Wiederherstellungsschlüssel dient").click();
  await expect(
    button(page, "Synchronisierung von einer lokalen Kopie neu starten"),
  ).toBeInViewport();
  await button(page, "Im Benutzerhandbuch nachlesen").click();
  const guide = page.locator(".guide-view");
  await expect(
    guide.getByRole("heading", {
      name: "Einen Arbeitsbereich synchronisieren",
      exact: true,
    }),
  ).toHaveAttribute("lang", "de");
  await expect(guide.locator("#recovery-key")).toBeInViewport();
  await expectGuideImages(page, "de");
});
