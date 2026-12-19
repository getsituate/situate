import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, expect, test, vi } from "vitest";
import ChatImage from "./ChatImage.vue";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
enableAutoUnmount(afterEach);
afterEach(() => invoke.mockReset());

const target = { kind: "attachment", id: "photo" };
const image = {
  type: "image" as const,
  mimeType: "image/png",
  data: `file-image:${JSON.stringify({ target, name: "photo.png" })}`,
};

test("a transcript image uses the current workspace and keeps its name when the preview fails", async () => {
  const preview = "data:image/png;base64,Ynlj";
  let finishPrevious!: (source: string) => void;
  invoke
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishPrevious = resolve;
        }),
    )
    .mockResolvedValueOnce(preview);
  const wrapper = mount(ChatImage, { props: { scope: "first", image } });
  await wrapper.setProps({ scope: "second" });
  await flushPromises();
  finishPrevious("data:image/png;base64,YQ==");
  await flushPromises();

  expect(invoke.mock.calls).toEqual([
    ["ai_attachment_preview", { scope: "first", target }],
    ["ai_attachment_preview", { scope: "second", target }],
  ]);
  expect(wrapper.get("img").attributes()).toMatchObject({
    src: preview,
    alt: "photo.png",
  });
  await wrapper.get("img").trigger("error");
  expect(wrapper.find("img").exists()).toBe(false);
  expect(wrapper.get("figcaption").text()).toBe("photo.png");
  expect(wrapper.get("[role=status]").text()).toBe(
    "⟦chat.attachmentUnavailable⟧",
  );
});

test("transcript updates keep a copied image loading or visible without rereading its bytes", async () => {
  invoke.mockResolvedValue({
    reference: { mimeType: "image/png" },
    bytes: [97, 98, 99],
  });
  const copied = { ...image, data: "attachment:copied" };
  const wrapper = mount(ChatImage, {
    props: { scope: "scope", image: copied },
  });
  await wrapper.setProps({ image: { ...copied } });
  await flushPromises();
  const rendered = wrapper.get("img").element;
  await wrapper.setProps({ image: { ...copied } });
  expect(wrapper.get("img").element).toBe(rendered);

  expect(invoke).toHaveBeenCalledExactlyOnceWith("ai_attachment_read", {
    scope: "scope",
    id: "copied",
  });
  expect(wrapper.get("img").attributes()).toMatchObject({
    src: "data:image/png;base64,YWJj",
    alt: "⟦chat.image⟧",
  });
  expect(wrapper.find("figcaption").exists()).toBe(false);
});

test.each([
  "file-image:{",
  'file-image:{"name":"file.png","target":{"kind":"url"}}',
])(
  "an invalid transcript image selector does not request a preview (%s)",
  async (data) => {
    const wrapper = mount(ChatImage, {
      props: { scope: "scope", image: { ...image, data } },
    });
    await flushPromises();
    expect(wrapper.find("img").exists()).toBe(false);
    expect(wrapper.get("[role=status]").text()).toBe(
      "⟦chat.attachmentUnavailable⟧",
    );
    expect(invoke).not.toHaveBeenCalled();
  },
);
