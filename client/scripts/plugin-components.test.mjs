import assert from "node:assert/strict";
import { test } from "node:test";
import {
  componentContract,
  componentReferenceIssues,
} from "./plugin-components.mjs";

test("reads declared Vue props, events and template slots, including v-model", () => {
  const contract = componentContract(
    "Widget.vue",
    `
    <script setup lang="ts">
    defineProps<{ label: string }>();
    defineEmits<{ confirm: [value: string] }>();
    defineModel<string>();
    </script>
    <template><div><slot /><slot name="actions" /><!-- <slot name="old" /> --></div></template>
  `,
  );
  assert.deepEqual(contract.props.sort(), [
    "label",
    "modelModifiers",
    "modelValue",
  ]);
  assert.deepEqual(contract.events.sort(), ["confirm", "update:modelValue"]);
  assert.deepEqual(contract.slots.sort(), ["actions", "default"]);
});

test("rejects slots that cannot be enumerated from the template", () => {
  assert.throws(
    () =>
      componentContract(
        "Widget.vue",
        '<template><slot :name="name" /></template>',
      ),
    /slot names must be statically enumerable/,
  );
});

test("reports missing, blank and stale component descriptions", () => {
  assert.deepEqual(
    componentReferenceIssues(
      "Widget",
      { props: ["label"], events: ["confirm"], slots: ["default"] },
      {
        props: {},
        events: { confirm: " " },
        slots: { default: "Content", old: "Removed" },
      },
    ),
    [
      "Widget props: missing description for label",
      "Widget events: missing description for confirm",
      "Widget slots: undeclared old",
    ],
  );
});
