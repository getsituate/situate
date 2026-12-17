import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { initialFormats, setPreferences } from "@situate/localization";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import GuideView from "./GuideView.vue";
import { openInNewTabKey } from "../layout/tab-navigation";
import { loadGuide, type GuideCatalog } from "./guide";

vi.mock("./guide", async (original) => ({
  ...(await original<typeof import("./guide")>()),
  loadGuide: vi.fn(),
}));
enableAutoUnmount(afterEach);

const catalog: GuideCatalog = {
  chapters: [
    {
      id: "get-started",
      title: "Getting started",
      translations: { de: "Erste Schritte" },
      groups: [
        { id: "workspaces", title: "Workspaces", articles: ["workspace"] },
      ],
    },
    {
      id: "daily-work",
      title: "Daily work",
      groups: [{ id: "notes", title: "Notes", articles: ["take-notes"] }],
    },
  ],
  featured: ["workspace", "take-notes"],
  articles: [
    {
      id: "workspace",
      lang: "en",
      title: "Create a workspace",
      summary: "Choose a folder for your files.",
      html: '<h2 id="choose-folder">Choose a folder</h2><p><a href="take-notes.html#first-note">Write a note</a></p>',
      sections: [{ id: "choose-folder", title: "Choose a folder" }],
      translations: {
        de: {
          lang: "de",
          title: "Arbeitsbereich erstellen",
          summary: "Wähle einen Ordner für deine Dateien.",
          html: '<h2 id="choose-folder">Ordner wählen</h2>',
          sections: [{ id: "choose-folder", title: "Ordner wählen" }],
        },
      },
    },
    {
      id: "take-notes",
      lang: "en",
      title: "Take notes",
      summary: "Write your first note.",
      html: '<h2 id="first-note">Write your first note</h2>',
      sections: [{ id: "first-note", title: "Write your first note" }],
    },
  ],
};

beforeEach(() => {
  vi.mocked(loadGuide).mockReset().mockResolvedValue(catalog);
});

test("recommended articles and the topic tree open the same targets on click or middle-click", async () => {
  const openInNewTab = vi.fn();
  const wrapper = mount(GuideView, {
    global: { provide: { [openInNewTabKey]: openInNewTab } },
    props: { target: {} },
    attachTo: document.body,
  });
  await flushPromises();
  expect(wrapper.get("h1").element).toBe(document.activeElement);
  expect(
    wrapper
      .findAll(".guide-recommendation strong")
      .map((title) => title.text()),
  ).toEqual(["Create a workspace", "Take notes"]);
  expect(wrapper.get('nav button[aria-current="page"]').text()).toBe(
    "⟦userGuide.allGuides⟧",
  );
  expect(
    wrapper
      .findAll("nav > details")
      .map((chapter) => chapter.attributes("open") !== undefined),
  ).toEqual([true, false]);
  await wrapper.get('nav button[aria-current="page"]').trigger("click");
  expect(wrapper.emitted("navigate")).toBeUndefined();

  await wrapper.get(".guide-recommendation").trigger("click");
  await wrapper.get("nav .guide-article-row").trigger("click");
  expect(wrapper.emitted("navigate")).toEqual([
    [{ kind: "view", viewId: "user-guide", contentId: "workspace" }],
    [{ kind: "view", viewId: "user-guide", contentId: "workspace" }],
  ]);
  await wrapper
    .get(".guide-recommendation")
    .trigger("mousedown", { button: 1 });
  await wrapper
    .get("nav .guide-article-row")
    .trigger("mousedown", { button: 1 });
  expect(openInNewTab.mock.calls).toEqual([
    [{ kind: "view", viewId: "user-guide", contentId: "workspace" }],
    [{ kind: "view", viewId: "user-guide", contentId: "workspace" }],
  ]);
  expect(wrapper.emitted("navigate")).toHaveLength(2);
});

test("restores an article's reading position and navigates to a linked section", async () => {
  const wrapper = mount(GuideView, {
    props: {
      target: { contentId: "workspace" },
      presentation: { scroll: 180 },
    },
  });
  await flushPromises();
  expect(wrapper.get(".guide-path").text()).toBe(
    "Getting started / Workspaces",
  );
  expect(wrapper.get('nav button[aria-current="page"]').text()).toBe(
    "Create a workspace",
  );
  const reader = wrapper.get(".guide-reader");
  expect(reader.element.scrollTop).toBe(180);
  reader.element.scrollTop = 320;
  await reader.trigger("scroll");
  expect(wrapper.emitted("presentation")).toEqual([[{ scroll: 320 }]]);

  await wrapper.get(".guide-prose a").trigger("click");
  expect(wrapper.emitted("navigate")).toEqual([
    [
      {
        kind: "view",
        viewId: "user-guide",
        contentId: "take-notes#first-note",
      },
    ],
  ]);
});

test("uses a translation when available and labels English fallback content", async () => {
  setPreferences({ language: "de", formats: initialFormats("de") });
  const translated = mount(GuideView, {
    props: { target: { contentId: "workspace" } },
  });
  const fallback = mount(GuideView, {
    props: { target: { contentId: "take-notes" } },
  });
  await flushPromises();

  expect(translated.get(".guide-path").text()).toBe(
    "Erste Schritte / Workspaces",
  );
  expect(
    translated
      .findAll(".guide-path span")
      .map((part) => part.attributes("lang")),
  ).toEqual(["de", "en"]);
  expect(translated.get("h1").text()).toBe("Arbeitsbereich erstellen");
  expect(translated.get("h1").attributes("lang")).toBe("de");
  expect(translated.find(".guide-language").exists()).toBe(false);
  expect(fallback.get("h1").text()).toBe("Take notes");
  expect(fallback.get("h1").attributes("lang")).toBe("en");
  expect(fallback.get(".guide-language").text()).toBe(
    "⟦userGuide.englishFallback⟧",
  );
});

test("offers retry and a way out when the catalog cannot be loaded", async () => {
  vi.mocked(loadGuide).mockRejectedValueOnce(
    new Error("Offline bundle unavailable"),
  );
  const wrapper = mount(GuideView, { props: { target: {} } });
  expect(wrapper.find(".guide-loading").exists()).toBe(true);
  await flushPromises();
  const error = wrapper.get(".situate-error-screen");
  expect(error.get('[role="alert"]').text()).toBe("⟦userGuide.readFailed⟧");
  const retry = error
    .findAll("button")
    .find((button) => button.text() === "⟦layoutHost.retry⟧")!;
  const leave = error
    .findAll("button")
    .find((button) => button.text() === "⟦layoutHost.chooseView⟧")!;
  await leave.trigger("click");
  expect(wrapper.emitted("navigate")).toEqual([[{ kind: "empty" }]]);
  await retry.trigger("click");
  await flushPromises();
  expect(wrapper.find(".situate-error-screen").exists()).toBe(false);
  expect(wrapper.get("h1").text()).toBe("⟦userGuide.title⟧");
});

test.each(["deleted-article", "workspace#deleted-section"])(
  "offers the contents when a saved target is no longer available (%s)",
  async (contentId) => {
    const wrapper = mount(GuideView, { props: { target: { contentId } } });
    await flushPromises();
    const error = wrapper.get(".situate-error-screen");
    expect(error.get('[role="alert"]').text()).toBe(
      "⟦userGuide.articleMissing⟧",
    );
    const contents = error
      .findAll("button")
      .find((button) => button.text() === "⟦userGuide.allGuides⟧")!;
    await contents.trigger("click");
    expect(wrapper.emitted("navigate")).toEqual([
      [{ kind: "view", viewId: "user-guide" }],
    ]);
  },
);
