<script setup lang="ts">
import { computed, nextTick, ref, useId, useTemplateRef, watch } from "vue";
import { t } from "@situate/localization";
import {
  SituateButton,
  SituateDialog,
  SituateField,
  SituateInput,
} from "@situate/ui";
import SyncIdentity from "./SyncIdentity.vue";
import type { ManagementDraft } from "./management";

const props = defineProps<{
  draft: ManagementDraft;
  email: string;
  workspaceName: string;
  deviceName?: string;
  busy: boolean;
  codeRejected: boolean;
  canDownload?: boolean;
}>();
const emit = defineEmits<{
  cancel: [];
  download: [];
  submit: [code?: string];
  editCode: [];
}>();
const id = useId();
const code = ref("");
const heading = useTemplateRef<HTMLElement>("heading");
const field = useTemplateRef<InstanceType<typeof SituateInput>>("field");
const labels = computed(() => {
  switch (props.draft.kind) {
    case "fence":
      return [t("syncManagement.revokeTitle"), t("syncManagement.revoke")];
    case "startDeletion":
      return [
        t("syncManagement.deleteTitle"),
        t("syncManagement.continueToCode"),
      ];
    case "code":
      return [t("syncManagement.verifyTitle"), t("syncPilot.verify")];
    case "delete":
      return [t("syncManagement.deleteTitle"), t("syncManagement.delete")];
  }
});
watch(
  () => props.draft.kind,
  async (kind) => {
    code.value = "";
    await nextTick();
    if (kind === "code") field.value?.focus();
    else heading.value?.focus();
  },
  { flush: "post" },
);
watch(
  () => props.codeRejected,
  (rejected) => {
    if (rejected) field.value?.focus();
  },
  { flush: "post" },
);
</script>

<template>
  <SituateDialog
    :open="true"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="
      draft.kind === 'code' ? `${id}-scope` : `${id}-scope ${id}-effect`
    "
    @cancel.prevent="!busy && emit('cancel')"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">{{ labels[0] }}</h2>
    </template>
    <div :id="`${id}-scope`" class="sync-management-scope">
      <strong data-localization-content="user">{{ workspaceName }}</strong>
      <SyncIdentity v-if="deviceName" kind="device" :name="deviceName" />
    </div>
    <form
      v-if="draft.kind === 'code'"
      :id="`${id}-code`"
      @submit.prevent="!busy && emit('submit', code)"
    >
      <SituateField
        :label="t('syncPilot.code')"
        :help="t('syncManagement.codeHelp', { email })"
        :error="codeRejected ? t('syncManagement.codeRejected') : undefined"
        announce
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="controlAttrs"
          ref="field"
          v-model="code"
          required
          inputmode="numeric"
          autocomplete="one-time-code"
          pattern="[0-9]{6}"
          :readonly="busy"
          @update:model-value="emit('editCode')"
        />
      </SituateField>
    </form>
    <p v-else :id="`${id}-effect`">
      {{
        t(
          draft.kind === "fence"
            ? "syncManagement.revokeEffect"
            : "syncManagement.deleteEffect",
        )
      }}
    </p>
    <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
    <template #actions>
      <SituateButton
        variant="secondary"
        size="small"
        autofocus
        :disabled="busy"
        @click="emit('cancel')"
        >{{ t("navigation.cancel") }}</SituateButton
      >
      <SituateButton
        v-if="draft.kind === 'startDeletion' && canDownload"
        variant="secondary"
        size="small"
        :disabled="busy"
        @click="emit('download')"
        >{{ t("syncDeletion.downloadFirst") }}</SituateButton
      >
      <SituateButton
        v-if="draft.kind === 'code'"
        :form="`${id}-code`"
        type="submit"
        size="small"
        :disabled="busy"
        >{{ labels[1] }}</SituateButton
      >
      <SituateButton
        v-else
        :variant="draft.kind === 'delete' ? 'danger' : 'primary'"
        size="small"
        :disabled="busy"
        @click="emit('submit')"
        >{{ labels[1] }}</SituateButton
      >
    </template>
  </SituateDialog>
</template>

<style scoped>
.sync-management-scope {
  display: grid;
  gap: var(--situate-space-2);
  overflow-wrap: anywhere;
}
</style>
