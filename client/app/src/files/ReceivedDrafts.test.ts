import { flushPromises, mount } from "@vue/test-utils";
import { expect, it, vi } from "vitest";
import ReceivedDrafts from "./ReceivedDrafts.vue";
import { filesRequest } from "./api";

vi.mock("./api", async (original) => ({
  ...(await original<typeof import("./api")>()),
  filesRequest: vi.fn(),
}));

it("reviews a received draft and saves its exact revision as a separate file", async () => {
  const request = vi.mocked(filesRequest);
  request.mockResolvedValueOnce({
    status: "ok",
    receivedDrafts: [
      { path: "Old.md", text: "Retained text", revision: "retained-revision" },
    ],
  });
  request.mockResolvedValueOnce({
    status: "saved",
    document: {
      path: "Recovered.md",
      version: { text: "Retained text", revision: "created" },
      html: "",
      issues: [],
    },
  });
  const wrapper = mount(ReceivedDrafts, {
    props: { workspaceId: "workspace", writable: true },
    attachTo: document.body,
  });
  try {
    await wrapper.get("button").trigger("click");
    await flushPromises();
    await wrapper
      .findAll("button")
      .find((button) => button.text() === "Old.md")!
      .trigger("click");
    expect(wrapper.get("textarea").element.value).toBe("Retained text");
    expect(wrapper.get("input").element.value).toBe("");
    await wrapper.get("input").setValue("Recovered");
    await wrapper.get("form").trigger("submit");
    await flushPromises();
    expect(request).toHaveBeenLastCalledWith({
      operation: "recoverDraftCopy",
      workspaceId: "workspace",
      path: "Old.md",
      expectedRevision: "retained-revision",
      destination: "Recovered.md",
    });
    expect(wrapper.emitted("saved")).toEqual([["Recovered.md"]]);
  } finally {
    wrapper.unmount();
  }
});
