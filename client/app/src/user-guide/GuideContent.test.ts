import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, test, vi } from "vitest";
import GuideContent from "./GuideContent.vue";
import type { GuideArticle } from "./guide";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
enableAutoUnmount(afterEach);

const terms = "https://www.anthropic.com/legal/consumer-terms";
const article: GuideArticle = {
  id: "workspace",
  lang: "en",
  title: "Create a workspace",
  summary: "Choose a folder for your files.",
  sections: [{ id: "choose-folder", title: "Choose a folder" }],
  html: `
    <h2 id="choose-folder">Choose a folder</h2>
    <p>Read more:</p>
    <a href="#choose-folder"><strong>Folder choices</strong></a>
    <a href="take-notes.html#first-note">Write a note</a>
    <a href="https://example.invalid/offsite">Other site</a>
    <a href="${terms}">Terms of Service</a>
  `,
};

test("distinguishes middle clicks on article links without opening unapproved links", async () => {
  const wrapper = mount(GuideContent, { props: { article } });
  await wrapper.get(".guide-prose p").trigger("click");
  await wrapper.get(".guide-prose strong").trigger("click");
  await wrapper
    .get('a[href="take-notes.html#first-note"]')
    .trigger("auxclick", { button: 1 });
  await wrapper
    .get('a[href="#choose-folder"]')
    .trigger("auxclick", { button: 2 });
  const offsite = new MouseEvent("click", { bubbles: true, cancelable: true });
  wrapper
    .get('a[href="https://example.invalid/offsite"]')
    .element.dispatchEvent(offsite);
  expect(offsite.defaultPrevented).toBe(true);
  expect(wrapper.emitted("open")).toEqual([
    [{ article: "workspace", section: "choose-folder" }],
    [{ article: "take-notes", section: "first-note" }, true],
  ]);
  expect(invoke).not.toHaveBeenCalled();
});

test("opens an approved external link through the system and keeps the article visible on failure", async () => {
  vi.mocked(invoke)
    .mockResolvedValueOnce(undefined)
    .mockRejectedValueOnce(new Error("No default browser"));
  const wrapper = mount(GuideContent, {
    props: { article },
    attachTo: document.body,
  });
  const link = wrapper.get(`a[href="${terms}"]`);
  await link.trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledExactlyOnceWith("open_web_link", {
    href: terms,
  });
  expect(wrapper.find('[role="alert"]').exists()).toBe(false);

  await link.trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="alert"]').text()).toBe(
    "⟦native.files.external.openFailed⟧",
  );
  await wrapper.get("dialog").trigger("cancel");
  expect(wrapper.find("dialog").exists()).toBe(false);
  expect(link.isVisible()).toBe(true);
  expect(wrapper.emitted("open")).toBeUndefined();
});
