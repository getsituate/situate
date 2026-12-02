import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, test, vi } from "vitest";
import ChatComposer from "./ChatComposer.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

afterEach(() => {
  vi.resetAllMocks();
  document.body.innerHTML = "";
});

test("the leading attachment button requests native file selection without sending", async () => {
  const wrapper = mount(ChatComposer, {
    props: { draft: "Keep this draft", connected: true, modelSelected: true },
  });
  const attach = wrapper.get<HTMLButtonElement>(".attach-action");
  expect(wrapper.get(".input-line").element.firstElementChild).toBe(
    attach.element,
  );
  expect(attach.attributes("aria-label")).toBe("⟦navigation.attachFile⟧");
  expect(attach.get("svg path").attributes("d")).toBe("M12 5v14M5 12h14");
  await attach.trigger("click");
  expect(wrapper.emitted("attach")).toEqual([[]]);
  expect(wrapper.get<HTMLTextAreaElement>("textarea").element.value).toBe(
    "Keep this draft",
  );
  expect(wrapper.emitted("send")).toBeUndefined();
  wrapper.unmount();
});

test("attachment availability and upload state remain independent of provider access", async () => {
  const wrapper = mount(ChatComposer, { props: { draft: undefined } });
  const attach = wrapper.get<HTMLButtonElement>(".attach-action");
  expect(attach.element.disabled).toBe(true);
  await wrapper.setProps({ draft: "Draft", connected: false });
  expect(attach.element.disabled).toBe(false);
  await wrapper.setProps({ attaching: true });
  expect(attach.element.disabled).toBe(true);
  expect(attach.attributes("aria-busy")).toBe("true");
  await wrapper.setProps({ attaching: false });
  expect(attach.element.disabled).toBe(false);
  expect(attach.attributes("aria-busy")).toBe("false");
  wrapper.unmount();
});

test("a text attachment is inspectable and removable without filling or sending the draft", async () => {
  const text = "Inbox thread <preview>\nID: 17";
  vi.mocked(invoke).mockResolvedValueOnce(text);
  const wrapper = mount(ChatComposer, {
    attachTo: document.body,
    props: {
      draft: "",
      connected: true,
      modelSelected: true,
      attachmentScope: "workspace",
      attachments: [
        { id: "note", mimeType: "text/plain", name: "Inbox item", size: 29 },
      ],
    },
  });
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("ai_attachment_preview", {
    scope: "workspace",
    target: { kind: "textAttachment", id: "note" },
  });
  expect(wrapper.get<HTMLTextAreaElement>("textarea").element.value).toBe("");
  expect(wrapper.get("button.reference-open").text()).toBe("Inbox item");
  await wrapper.get("button.reference-open").trigger("click");
  expect(wrapper.get("dialog").attributes("open")).toBeDefined();
  expect(wrapper.get("pre").element.textContent).toBe(text);
  await wrapper.get("dialog button").trigger("click");
  expect(wrapper.get("dialog").attributes("open")).toBeUndefined();
  await wrapper.get("button.remove-attachment").trigger("click");
  expect(wrapper.emitted("removeAttachment")).toEqual([["note"]]);
  expect(wrapper.emitted("send")).toBeUndefined();
  wrapper.unmount();
});

test("a text-backed file placeholder stays removable without offering a preview", async () => {
  vi.mocked(invoke).mockResolvedValueOnce("");
  const wrapper = mount(ChatComposer, {
    props: {
      draft: "",
      attachmentScope: "workspace",
      attachments: [
        {
          id: "external",
          mimeType: "text/plain",
          name: "Outside.txt",
          size: 12,
        },
      ],
    },
  });
  await flushPromises();
  expect(wrapper.get(".draft-attachment").text()).toContain("Outside.txt");
  expect(wrapper.find("button.reference-open").exists()).toBe(false);
  expect(wrapper.find(".error-dialog").exists()).toBe(false);
  await wrapper.get("button.remove-attachment").trigger("click");
  expect(wrapper.emitted("removeAttachment")).toEqual([["external"]]);
  wrapper.unmount();
});

test("a failed text preview reports the error after a click and can be retried", async () => {
  vi.mocked(invoke)
    .mockRejectedValueOnce("native.ai.conversation.versionInvalid")
    .mockRejectedValueOnce("native.ai.conversation.versionInvalid")
    .mockResolvedValueOnce("Recovered text");
  const wrapper = mount(ChatComposer, {
    attachTo: document.body,
    props: {
      draft: "",
      attachmentScope: "workspace",
      attachments: [
        { id: "note", mimeType: "text/plain", name: "Inbox item", size: 14 },
      ],
    },
  });
  await flushPromises();
  expect(wrapper.find(".error-dialog").exists()).toBe(false);

  await wrapper.get("button.reference-open").trigger("click");
  await flushPromises();
  expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
    "⟦chat.attachmentUnavailable⟧",
  );
  await wrapper.get(".error-dialog button").trigger("click");
  expect(wrapper.find(".error-dialog").exists()).toBe(false);

  await wrapper.get("button.reference-open").trigger("click");
  await flushPromises();
  expect(wrapper.get("dialog[open] pre").text()).toBe("Recovered text");
  expect(wrapper.find(".error-dialog").exists()).toBe(false);
  wrapper.unmount();
});

test("paste intercepts image-only clipboard data but leaves plain text paste to the textarea", async () => {
  const wrapper = mount(ChatComposer, { props: { draft: "Keep typing" } });
  const field = wrapper.get("textarea").element;
  const image = new File(["image bytes"], "screenshot.png", {
    type: "image/png",
  });
  for (const [files, types] of [
    [[], ["text/plain"]],
    [[image], ["Files", "text/plain"]],
    [[image], ["Files"]],
  ] as const) {
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: { files, types } });
    field.dispatchEvent(paste);
    expect(paste.defaultPrevented).toBe(
      !types.some((type) => type === "text/plain"),
    );
  }
  await wrapper.setProps({ draft: undefined });
  const readOnlyPaste = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(readOnlyPaste, "clipboardData", {
    value: { files: [image], types: ["Files"] },
  });
  field.dispatchEvent(readOnlyPaste);
  expect(readOnlyPaste.defaultPrevented).toBe(false);
  expect(wrapper.emitted("pasteImages")).toEqual([[[image]], [[image]]]);
  expect(wrapper.emitted("send")).toBeUndefined();
  wrapper.unmount();
});

test("question answers use the full composer without requiring a model", async () => {
  const wrapper = mount(ChatComposer, {
    props: {
      draft: "My own answer",
      question: true,
      connected: false,
      modelSelected: false,
      description: "question-text",
      dictationSupported: true,
      dictationReady: true,
    },
  });
  expect(wrapper.get("label").text()).toBe("⟦chatQuestion.answer⟧");
  expect(wrapper.get("textarea").attributes("aria-describedby")).toBe(
    "question-text",
  );
  expect(wrapper.find(".attach-action").exists()).toBe(true);
  expect(wrapper.find(".composer-selectors").exists()).toBe(true);
  await wrapper.get("textarea").trigger("keydown", { key: "Enter" });
  expect(wrapper.emitted("send")).toEqual([["steering"]]);
  await wrapper.setProps({ busy: true });
  await wrapper.get("textarea").trigger("keydown", { key: "Enter" });
  expect(wrapper.emitted("send")).toHaveLength(1);
});
