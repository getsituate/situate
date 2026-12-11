<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useId, useTemplateRef } from "vue";
import { localizeError, t, type MessageKey } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { workspaceSyncSetup, type PreviousConnection } from "./setup";
import type { PreviousReason } from "./previous-connection";

const props = defineProps<{
  scope: string;
  bindingId: string;
  reason?: PreviousReason;
  name: string;
  folder?: string;
  primary?: boolean;
  hideAction?: boolean;
}>();
const emit = defineEmits<{ local: [previous: PreviousConnection] }>();
const id = useId();
const trigger = useTemplateRef<InstanceType<typeof SituateButton>>("trigger");
const confirm = ref<PreviousReason>();
const busy = ref(false);
const error = ref<MessageKey>();
let active = true;
onBeforeUnmount(() => (active = false));

async function useLocal() {
  const reason = confirm.value;
  if (busy.value || !reason) return;
  const { scope, bindingId } = props;
  busy.value = true;
  try {
    const reply = await workspaceSyncSetup(scope, {
      action: "useLocal",
      bindingId,
      reason,
    });
    if (!active || props.scope !== scope || props.bindingId !== bindingId)
      return;
    if (
      reply.kind !== "status" ||
      reply.status !== "localAfterPrevious" ||
      (reply.previous && reply.previous.bindingId !== bindingId)
    )
      throw new Error();
    emit("local", reply.previous ?? { bindingId, reason });
  } catch (cause) {
    if (active && props.scope === scope && props.bindingId === bindingId) {
      confirm.value = undefined;
      error.value =
        cause === "syncSetup.workspaceBusy"
          ? "syncManagement.busy"
          : "syncSetup.useLocalFailed";
    }
  } finally {
    if (active) busy.value = false;
  }
}

async function dismissError() {
  error.value = undefined;
  await nextTick();
  trigger.value?.element?.focus();
}
</script>

<template>
  <SituateButton
    v-if="!hideAction"
    ref="trigger"
    :variant="primary ? 'primary' : 'secondary'"
    size="small"
    @click="confirm = reason"
  >
    {{ t("syncConnection.keepLocal") }}
  </SituateButton>
  <SituateDialog
    :open="!!confirm"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-effect`"
    @cancel.prevent="!busy && (confirm = undefined)"
  >
    <template #header>
      <h2 :id="`${id}-title`">{{ t("syncConnection.keepLocalTitle") }}</h2>
    </template>
    <p>
      <strong data-localization-content="user">{{ name }}</strong>
    </p>
    <p v-if="folder" data-localization-content="user">{{ folder }}</p>
    <p :id="`${id}-effect`">{{ t("syncConnection.keepLocalEffect") }}</p>
    <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
    <template #actions>
      <SituateButton
        variant="secondary"
        autofocus
        :disabled="busy"
        @click="confirm = undefined"
        >{{ t("navigation.cancel") }}</SituateButton
      >
      <SituateButton :disabled="busy" @click="useLocal">{{
        t("syncConnection.keepLocal")
      }}</SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="dismissError"
  />
</template>
