<script setup lang="ts">
import { onBeforeUnmount, ref, useId } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import "@situate/localization/plugin-management";
import { SituateButton, SituateDialog } from "@situate/ui";

const props = defineProps<{
  scope: string;
  develop: (assignment: string) => Promise<void>;
}>();
const emit = defineEmits<{ error: [error: unknown] }>();
const id = useId();
interface Notice {
  kind: "removed" | "missing";
  cleanupError?: string | null;
}
const notice = ref<Notice | null>(null);
const busy = ref(false);
let current = true;
onBeforeUnmount(() => {
  current = false;
});

function migration(dismiss: boolean) {
  return invoke<Notice | null>("mail_migration", {
    scope: props.scope,
    dismiss,
  });
}
void migration(false).then(
  (result) => {
    if (!current) return;
    notice.value = result;
    if (result?.cleanupError) emit("error", result.cleanupError);
  },
  (error) => {
    if (current) emit("error", error);
  },
);

async function close(adapt = false) {
  if (busy.value) return;
  busy.value = true;
  try {
    if (adapt) await props.develop(t("mailMigration.assignment"));
    if (!current) return;
    notice.value = null;
    await migration(true);
  } catch (error) {
    if (current) emit("error", error);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <SituateDialog
    v-if="notice"
    :open="true"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-body`"
    @cancel.prevent="close()"
  >
    <template #header>
      <h2 :id="`${id}-title`">{{ t("mailMigration.title") }}</h2>
    </template>
    <div :id="`${id}-body`">
      <p>
        {{
          t(
            notice.kind === "removed"
              ? "mailMigration.removed"
              : "mailMigration.missing",
          )
        }}
      </p>
      <p>{{ t("mailMigration.help") }}</p>
    </div>
    <template #actions>
      <SituateButton
        variant="secondary"
        autofocus
        :disabled="busy"
        @click="close()"
      >
        {{ t("mailMigration.close") }}
      </SituateButton>
      <SituateButton :disabled="busy" @click="close(true)">
        {{ t("mailMigration.action") }}
      </SituateButton>
    </template>
  </SituateDialog>
</template>
