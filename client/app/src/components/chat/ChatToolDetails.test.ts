import { mount } from "@vue/test-utils";
import { expect, it } from "vitest";
import ChatToolDetails from "./ChatToolDetails.vue";

it("puts mixed results ahead of the input without changing recorded JSON values", () => {
  const exactJson = '{"offset":9007199254740993,"entries":[]}';
  const image = {
    type: "image" as const,
    data: "attachment:receipt",
    mimeType: "image/png",
  };
  const wrapper = mount(ChatToolDetails, {
    global: { stubs: { ChatImage: true } },
    props: {
      scope: "synthetic",
      call: {
        id: "read",
        key: "read",
        name: "read",
        args: { path: "receipt.png" },
        state: "completed",
        result: {
          role: "toolResult",
          toolCallId: "read",
          toolName: "read",
          isError: false,
          timestamp: 0,
          content: [
            { type: "text", text: "Receipt for the reading evening." },
            image,
            { type: "text", text: '{"path":"receipt.png"}' },
            { type: "text", text: exactJson },
          ],
        },
      },
    },
  });
  expect(wrapper.findAll("h4").map((heading) => heading.text())).toEqual([
    "⟦chat.result⟧",
    "⟦chat.input⟧",
  ]);
  expect(wrapper.get(".tool-output p").text()).toBe(
    "Receipt for the reading evening.",
  );
  expect(wrapper.getComponent({ name: "ChatImage" }).props()).toMatchObject({
    scope: "synthetic",
    image,
  });
  expect(
    wrapper.findAll(".tool-output pre").map((node) => node.text()),
  ).toEqual(['{\n  "path": "receipt.png"\n}', exactJson]);
  expect(wrapper.get(".tool-input code").text()).toBe("read");
  expect(wrapper.get(".tool-input pre").text()).toBe(
    '{\n  "path": "receipt.png"\n}',
  );
  wrapper.unmount();
});
