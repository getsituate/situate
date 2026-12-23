import { SituateIcon } from "@situate/ui";
import { mount } from "@vue/test-utils";
import { expect, it } from "vitest";
import SyncIdentity from "./SyncIdentity.vue";

it.each([
  ["iPhone · 7K3M", "smartphone"],
  ["iPad · 9F2A", "tablet"],
  ["iPhone", "smartphone"],
  ["iPad · 9F2A (sign-in 2)", "tablet"],
  ["Studio.local", "computer"],
  ["iPhone-backups.local", "computer"],
])("shows the device icon for %s without changing its label", (name, icon) => {
  const view = mount(SyncIdentity, { props: { kind: "device", name } });
  expect(view.getComponent(SituateIcon).props("name")).toBe(icon);
  expect(view.text()).toBe(name);
});

it("keeps the workspace icon even when a folder has a device name", () => {
  const view = mount(SyncIdentity, {
    props: { kind: "workspace", name: "iPhone · 7K3M" },
  });
  expect(view.getComponent(SituateIcon).props("name")).toBe("workspace");
});
