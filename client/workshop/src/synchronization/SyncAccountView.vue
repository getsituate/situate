<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import {
  SituateButton,
  SituateDialog,
  SituateIconButton,
  SituateInput,
} from "../ui";
import SyncCodeForm from "./SyncCodeForm.vue";
import copy from "../localization/en.synchronization.json";
import type { SyncAction, SyncPage, SyncStore } from "./model";

const props = defineProps<{
  page: SyncPage;
  store: SyncStore;
  active: boolean;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const id = useId();
const heading = ref<HTMLHeadingElement>();
const dialogHeading = ref<HTMLHeadingElement>();
const emailInput = ref<InstanceType<typeof SituateInput>>();
const email = ref("");
const inUse = ref(false);
const taskOpen = computed(
  () => props.page.step !== "account-settings" && !!props.page.account,
);
const taskTitle = computed(() => {
  switch (props.page.step) {
    case "change-email":
      return copy.changeEmail;
    case "verify-email":
      return copy.verifyEmailAddress;
    default:
      return copy.verifyAccountDeletion;
  }
});

watch(
  () => props.page.step,
  async (step) => {
    if (!props.active) return;
    await nextTick();
    if (step === "account-settings" && !props.page.confirmation)
      heading.value?.focus();
    else if (step === "change-email") emailInput.value?.focus();
    else if (taskOpen.value) dialogHeading.value?.focus();
  },
  { immediate: true },
);

function changeEmail() {
  email.value = "";
  inUse.value = false;
  emit("action", { type: "change-email" });
}
function requestChange() {
  inUse.value = props.store.registered.includes(
    email.value.trim().toLowerCase(),
  );
  if (!inUse.value)
    emit("action", { type: "request-email-change", email: email.value });
}
function cancelTask() {
  emit("action", { type: "cancel-account-task" });
}
</script>

<template>
  <section class="sync-account-view" aria-label="Situate account">
    <header class="sync-account-heading">
      <SituateIconButton
        v-if="page.mode !== 'settings'"
        icon="back"
        :label="copy.backToSynchronization"
        @click="emit('action', { type: 'back' })"
      />
      <h3 ref="heading" tabindex="-1">Situate account</h3>
    </header>
    <template v-if="page.account">
      <p>{{ page.account }}</p>
      <div class="sync-account-actions">
        <SituateButton variant="secondary" size="small" @click="changeEmail">{{
          copy.changeEmail
        }}</SituateButton>
        <SituateButton
          variant="secondary"
          size="small"
          @click="
            emit('action', {
              type: 'confirm',
              confirmation: { kind: 'sign-out' },
            })
          "
          >Sign out on all devices</SituateButton
        >
        <SituateButton
          variant="secondary"
          size="small"
          @click="
            emit('action', {
              type: 'confirm',
              confirmation: { kind: 'delete-account' },
            })
          "
          >Delete account</SituateButton
        >
      </div>
    </template>
    <p v-else>{{ copy.accountUnavailable }}</p>
    <SituateDialog
      :open="taskOpen"
      :aria-labelledby="`${id}-title`"
      @cancel.prevent="cancelTask"
    >
      <template #header>
        <h2 :id="`${id}-title`" ref="dialogHeading" tabindex="-1">
          {{ taskTitle }}
        </h2>
        <SituateIconButton
          icon="close"
          :label="copy.closeAccountTask"
          @click="cancelTask"
        />
      </template>
      <form
        v-if="page.step === 'change-email'"
        :id="`${id}-form`"
        class="sync-address-form"
        @submit.prevent="requestChange"
      >
        <label :for="id">New email address</label>
        <SituateInput
          :id="id"
          ref="emailInput"
          v-model="email"
          type="email"
          required
          autofocus
          :aria-invalid="inUse || undefined"
          :aria-describedby="inUse ? `${id}-error` : undefined"
        />
        <div v-if="inUse" :id="`${id}-error`" role="alert">
          {{ copy.emailInUse }}
        </div>
      </form>
      <SyncCodeForm
        v-else-if="taskOpen"
        :key="page.step"
        :id="`${id}-form`"
        :email="page.step === 'verify-email' ? page.email : page.account"
        @verify="emit('action', { type: 'verify-code', code: $event })"
      />
      <template #actions>
        <SituateButton
          v-if="page.step === 'verify-email'"
          variant="secondary"
          size="small"
          @click="emit('action', { type: 'back' })"
          >Back</SituateButton
        >
        <SituateButton
          v-else
          variant="secondary"
          size="small"
          @click="cancelTask"
          >Cancel</SituateButton
        >
        <SituateButton :form="`${id}-form`" type="submit" size="small">
          {{ page.step === "change-email" ? "Send code" : "Verify code" }}
        </SituateButton>
      </template>
    </SituateDialog>
  </section>
</template>

<style scoped>
.sync-account-view {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-3);
}
.sync-account-heading {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
}
.sync-account-view :is(h2, h3):focus {
  outline: none;
}
.sync-account-view :is(h3, p) {
  margin: 0;
}
.sync-address-form {
  display: grid;
  gap: var(--situate-space-2);
}
.sync-address-form :deep(.situate-input) {
  inline-size: 100%;
}
.sync-account-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
}
</style>
