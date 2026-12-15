<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, useId, watch } from "vue";
import AppShell from "../components/AppShell.vue";
import NavigationSidebar from "../navigation/NavigationSidebar.vue";
import { createNavigationState } from "../navigation/model";
import TabsView from "../tabs/TabsView.vue";
import { reduceTabs, type TabsAction } from "../tabs/model";
import { SituateButton, SituateDialog, SituateLoading } from "../ui";
import copy from "../localization/en.synchronization.json";
import SyncPairingCode from "./SyncPairingCode.vue";
import type { PairingRequest } from "./model";
import { createSyncTabs } from "./pane-navigation";

const props = defineProps<{
  request: PairingRequest;
  mobile: boolean;
  visible: boolean;
}>();
const emit = defineEmits<{
  decision: [kind: "approve" | "reject", requestId: number];
}>();
const tabs = shallowRef(createSyncTabs("day"));
const sidebar = createNavigationState("dashboard");
const result = ref<HTMLElement>();
const heading = ref<HTMLHeadingElement>();
const title = useId();
const summary = useId();
const pending = computed(() => props.request.status === "pending");
const dialogOpen = computed(() => props.visible && pending.value);
const waiting = computed(
  () => props.request.comparison === "approverConfirmed",
);
const outcome = computed(() =>
  (props.request.status === "approved"
    ? copy.approvalGranted
    : copy.approvalNotGranted
  ).replace("{device}", props.request.requester),
);
const description = computed(() =>
  copy.approvalRequest
    .replace("{device}", props.request.requester)
    .replace("{workspace}", props.request.workspace),
);

watch(dialogOpen, async (open, wasOpen) => {
  await nextTick();
  if (open) heading.value?.focus();
  else if (wasOpen && props.visible) result.value?.focus();
});
watch(
  waiting,
  (value) => {
    if (value && dialogOpen.value) heading.value?.focus();
  },
  { flush: "post" },
);
function decline() {
  emit("decision", "reject", props.request.id);
}
function act(action: TabsAction) {
  tabs.value = reduceTabs(tabs.value, action);
}
</script>

<template>
  <div class="approval-device">
    <AppShell :workspace-name="request.workspace" :mobile="mobile">
      <template #default="navigation">
        <TabsView
          :state="tabs"
          :mobile="mobile"
          :workspace-name="request.workspace"
          :show-navigation="navigation.showNavigation"
          :navigation-id="navigation.navigationId"
          :navigation-open="navigation.navigationOpen"
          @action="act"
          @open-navigation="navigation.openNavigation"
        />
      </template>
      <template #sidebar-content="navigation">
        <NavigationSidebar
          :state="sidebar"
          :topics="tabs"
          @topic-action="act"
          @navigate="navigation.closeNavigation"
        />
      </template>
      <template v-if="!pending" #sync-actions>
        <span
          ref="result"
          class="approval-outcome"
          role="status"
          tabindex="-1"
          >{{ outcome }}</span
        >
      </template>
    </AppShell>
    <SituateDialog
      :open="dialogOpen"
      :aria-labelledby="title"
      :aria-describedby="summary"
      @cancel.prevent="decline"
    >
      <template #header>
        <h2 :id="title" ref="heading" tabindex="-1" autofocus>
          {{ copy.approvalTitle }}
        </h2>
      </template>
      <p :id="summary">{{ description }}</p>
      <SituateLoading
        v-if="waiting"
        pending
        placement="inline"
        :label="
          copy.waitingForConfirmation.replace('{device}', request.requester)
        "
      />
      <template v-else>
        <p>{{ copy.approvalGuidance }}</p>
        <SyncPairingCode :code="request.approvalCode" />
      </template>
      <template #actions>
        <SituateButton size="small" variant="secondary" @click="decline">{{
          copy.declineDevice
        }}</SituateButton>
        <SituateButton
          v-if="!waiting"
          size="small"
          @click="emit('decision', 'approve', request.id)"
          >{{ copy.approveDevice }}</SituateButton
        >
      </template>
    </SituateDialog>
  </div>
</template>

<style scoped>
.approval-device {
  height: 100%;
  min-height: 0;
}
.approval-device h2:focus {
  outline: none;
}
.approval-outcome {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
  font-size: var(--situate-text-small);
  color: var(--situate-muted);
}
.approval-outcome:focus {
  outline: none;
}
</style>
