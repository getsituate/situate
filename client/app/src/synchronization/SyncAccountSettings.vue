<script setup lang="ts">
import {
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  useTemplateRef,
} from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateSelect } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { syncAccount } from "./pilot";

const id = useId();
const addresses = ref<string[]>([]);
const selected = ref("");
const loading = ref(true);
const failed = ref(false);
const error = ref(false);
const dialog = ref<"signIn" | "manage">();
const heading = useTemplateRef<HTMLElement>("heading");
let active = true;
onBeforeUnmount(() => (active = false));

async function refresh() {
  loading.value = true;
  try {
    const reply = await syncAccount({ action: "savedAccounts" });
    if (!active) return;
    if (reply.kind !== "savedAccounts") throw new Error();
    addresses.value = reply.emails;
    if (!reply.emails.includes(selected.value))
      selected.value = reply.emails.length === 1 ? reply.emails[0]! : "";
    failed.value = false;
  } catch {
    if (active) failed.value = error.value = true;
  } finally {
    if (active) loading.value = false;
  }
}
onMounted(refresh);

async function closeDialog() {
  dialog.value = undefined;
  await refresh();
  await nextTick();
  heading.value?.focus();
}
</script>

<template>
  <section class="settings-group" :aria-labelledby="`${id}-title`">
    <h3 :id="`${id}-title`" ref="heading" tabindex="-1">
      {{ t("syncConnection.signInHeading") }}
    </h3>
    <p v-if="loading" role="status">{{ t("workspace.working") }}</p>
    <SituateButton v-else-if="failed" size="small" @click="refresh">
      {{ t("syncExchange.checkAgain") }}
    </SituateButton>
    <template v-else>
      <p v-if="!addresses.length">{{ t("syncConnection.notSignedIn") }}</p>
      <div v-else>
        <p v-if="addresses.length === 1">
          {{ t("syncPilot.sessionSaved", { email: selected }) }}
        </p>
        <template v-else>
          <label :for="`${id}-account`">{{
            t("syncConnection.manageSignInFor")
          }}</label>
          <SituateSelect
            :id="`${id}-account`"
            :model-value="selected"
            @update:model-value="selected = String($event)"
          >
            <option value="" disabled>
              {{ t("syncPilot.chooseAccount") }}
            </option>
            <option
              v-for="address in addresses"
              :key="address"
              :value="address"
              data-localization-content="user"
            >
              {{ address }}
            </option>
          </SituateSelect>
        </template>
      </div>
      <div class="settings-actions">
        <SituateButton
          v-if="selected"
          variant="secondary"
          size="small"
          @click="dialog = 'manage'"
        >
          {{ t("syncConnection.manageSignIn") }}
        </SituateButton>
        <SituateButton
          :variant="addresses.length ? 'secondary' : 'primary'"
          size="small"
          @click="dialog = 'signIn'"
        >
          {{
            t(
              addresses.length
                ? "syncConnection.addAccount"
                : "syncPilot.signInAction",
            )
          }}
        </SituateButton>
      </div>
    </template>
  </section>
  <SyncSignIn
    v-if="dialog"
    :saved-email="dialog === 'manage' ? selected : undefined"
    :new-sign-in="dialog === 'signIn'"
    @close="closeDialog"
  />
  <ErrorDialog
    :open="error"
    :message="t('syncPilot.couldNotCheckAccounts')"
    @dismiss="error = false"
  />
</template>

<style scoped>
.settings-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
}
</style>
