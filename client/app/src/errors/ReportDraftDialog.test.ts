import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import ReportDraftDialog from "./ReportDraftDialog.vue";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
enableAutoUnmount(afterEach);
beforeEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  invoke.mockReset();
});

function render() {
  const view = mount(ReportDraftDialog, {
    attachTo: document.body,
    props: {
      format: (description) =>
        `${description ? `${description}\n\n` : ""}Code: io`,
    },
  });
  const button = (text: string) =>
    view
      .findAll<HTMLButtonElement>("button")
      .find((control) => control.text() === text)!;
  return { view, button };
}

test("shows the fixed envelope and cancels without opening a draft", async () => {
  const { view, button } = render();
  expect(view.findAll("dt, dd").map((field) => field.text())).toEqual([
    "To",
    "bugs@getsituate.com",
    "Subject",
    "Situate problem report",
  ]);
  expect(view.get("pre").element.textContent).toBe("Code: io");
  await view.get("textarea").setValue("Unsubmitted description");
  await button("Cancel").trigger("click");
  expect(view.emitted("close")).toHaveLength(1);
  expect(invoke).not.toHaveBeenCalled();
});

test("passes the exact preview to the native draft command and preserves it in the copy fallback", async () => {
  invoke.mockRejectedValueOnce(new Error("private mail error"));
  const { view, button } = render();
  const description = "Grüße & 日本語\nWhile saving notes.";
  const expected = "Grüße & 日本語\nWhile saving notes.\n\nCode: io";
  await view.get("textarea").setValue(description);
  expect(view.get("pre").element.textContent).toBe(expected);
  expect(invoke).not.toHaveBeenCalled();
  await button("Open email draft").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledExactlyOnceWith("recovery_open_email", {
    body: expected,
  });
  expect(view.get("dialog").text()).toContain(
    "The email draft couldn’t be opened.",
  );
  expect(view.text()).not.toContain("private mail error");
  expect(view.get("h3").element).toBe(document.activeElement);
  const copy = view.get<HTMLTextAreaElement>("textarea").element;
  expect(copy.readOnly).toBe(true);
  expect(copy.value).toBe(expected);
  await button("Select report text").trigger("click");
  expect(copy.value.slice(copy.selectionStart, copy.selectionEnd)).toBe(
    expected,
  );
  await button("Back").trigger("click");
  const input = view.get<HTMLTextAreaElement>("textarea").element;
  expect(input.value).toBe(description);
  expect(input).toBe(document.activeElement);
  expect(view.get("pre").element.textContent).toBe(expected);
  expect(invoke).toHaveBeenCalledTimes(1);
});

test("keeps the approved text stable while opening and confirms only draft creation", async () => {
  let finish!: (opened: boolean) => void;
  const opening = new Promise<boolean>((resolve) => {
    finish = resolve;
  });
  invoke.mockReturnValueOnce(opening);
  const { view, button } = render();
  const open = button("Open email draft");
  await open.trigger("click");
  expect(open.element.disabled).toBe(true);
  expect(button("Cancel").element.disabled).toBe(true);
  expect(view.get<HTMLTextAreaElement>("textarea").element.readOnly).toBe(true);
  await view.get("dialog").trigger("cancel");
  expect(view.emitted("close")).toBeUndefined();
  finish(true);
  await flushPromises();
  expect(invoke).toHaveBeenCalledExactlyOnceWith("recovery_open_email", {
    body: "Code: io",
  });
  expect(view.get("dialog").text()).toContain("No email has been sent.");
  await button("Close").trigger("click");
  expect(view.emitted("close")).toHaveLength(1);
});
