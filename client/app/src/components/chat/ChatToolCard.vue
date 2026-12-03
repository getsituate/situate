<script setup lang="ts">
import { SituateButton, SituateDisclosure, SituateIcon } from "@situate/ui";
import { computed, inject, ref, watch } from "vue";
import { t } from "@situate/localization";
import ChatToolDetails from "./ChatToolDetails.vue";
import ChatFileChanges from "./ChatFileChanges.vue";
import ChatBatchChanges from "./ChatBatchChanges.vue";
import {
  skillIdentity,
  toolCaption,
  toolCategory,
  toolCategoryIcon,
} from "./work-history";
import { workspaceCoordinator } from "../../layout/registry";
import type { ViewTarget } from "../../layout/navigation";
import { openInNewTabKey } from "../../layout/tab-navigation";
import type { DocumentReference } from "../../ai/document-sources/contract.js";

import {
  verifiedChange,
  documentLinks,
  importChangeReceipts,
  type ToolView,
} from "./transcript";

const props = defineProps<{ call: ToolView; scope: string }>();
const batch = computed(() => importChangeReceipts(props.call));
const isBatch = computed(() => props.call.name === "create_batch");
const batchOpen = ref(false);
const technicalOpen = ref(false);
watch(batchOpen, () => {
  technicalOpen.value = false;
});
const changes = computed(() => {
  const direct = verifiedChange(props.call);
  return direct ? [direct] : [];
});
const status = computed(() => {
  if (["running", "started", "pending", "intent"].includes(props.call.state))
    return { kind: "running", label: t("chat.running") };
  if (["completed", "succeeded"].includes(props.call.state))
    return { kind: "completed", label: t("chat.completed") };
  if (["failed", "error"].includes(props.call.state))
    return { kind: "failed", label: t("chat.failed") };
  if (["cancelled", "aborted"].includes(props.call.state))
    return { kind: "cancelled", label: t("chat.cancelled") };
  return { kind: "interrupted", label: t("chat.interrupted") };
});
const skill = computed(() =>
  props.call.name === "load_plugin_skill"
    ? skillIdentity(props.call)
    : undefined,
);
const plugin = computed(() => skill.value?.plugin ?? props.call.pluginName);
const links = computed(() =>
  batchOpen.value ? documentLinks(props.call) : [],
);
const openInNewTab = inject(openInNewTabKey, undefined);
function openDocument(document: DocumentReference, inNewTab = false) {
  const target: ViewTarget = { kind: "view", viewId: "documents" };
  const presentation = { document: { ...document } };
  if (inNewTab) openInNewTab?.(target, presentation);
  else
    void workspaceCoordinator(props.scope)?.open(
      target,
      undefined,
      undefined,
      presentation,
    );
}
</script>

<template>
  <article
    :class="['tool-card', { 'change-card': isBatch || changes.length > 0 }]"
  >
    <ChatFileChanges
      v-if="!isBatch"
      :changes="changes"
      :line-diff="call.name === 'edit'"
      :is-error="call.result?.isError"
    />
    <SituateDisclosure
      v-model:open="batchOpen"
      class="call-details"
      custom-indicator
    >
      <template #label>
        <span class="tool-icon">
          <SituateIcon
            :name="
              plugin
                ? 'plugins'
                : changes.length
                  ? 'code'
                  : toolCategoryIcon[toolCategory(call)]
            "
          />
        </span>
        <span class="tool-title">
          <span v-if="changes.length" class="tool-name">{{
            t("chat.technicalDetails")
          }}</span>
          <span v-else class="tool-name" data-localization-content="user">{{
            isBatch && batch
              ? t(
                  batch.files.length === 1
                    ? "files.countOne"
                    : "files.countMany",
                  { count: batch.files.length },
                )
              : skill
                ? (skill.name ?? t("chat.skill"))
                : toolCaption(call)
          }}</span>
          <span
            v-if="plugin"
            class="plugin-name"
            :aria-label="t('chat.usingPlugin', { name: plugin })"
            data-localization-content="identity"
            >{{ plugin }}</span
          >
          <span
            v-if="isBatch || status.kind !== 'completed'"
            class="tool-state"
            :data-state="status.kind"
            >{{ status.label }}</span
          >
        </span>
        <SituateIcon name="chevron" class="tool-chevron" />
      </template>
      <ChatBatchChanges
        v-if="isBatch && batchOpen && batch"
        :scope="scope"
        :batch="batch"
        :is-error="call.result?.isError"
      />
      <SituateDisclosure
        v-if="isBatch && batchOpen"
        v-model:open="technicalOpen"
        class="batch-technical"
      >
        <template #label>{{ t("chat.technicalDetails") }}</template>
        <ChatToolDetails
          v-if="technicalOpen"
          :call="call"
          :scope="scope"
          :aria-label="t('chat.technicalDetails')"
          role="region"
          tabindex="0"
        />
      </SituateDisclosure>
      <ul v-if="links.length">
        <li v-for="{ ref, title } in links" :key="ref.id">
          <SituateButton
            type="button"
            variant="ghost"
            @click="openDocument(ref)"
            @mousedown.middle.prevent="openDocument(ref, true)"
          >
            <span v-if="title" data-localization-content="external">{{
              title
            }}</span>
            <span v-else>{{ t("documents.openReference") }}</span>
          </SituateButton>
        </li>
      </ul>
      <ChatToolDetails v-if="!isBatch" :call="call" :scope="scope" />
    </SituateDisclosure>
  </article>
</template>

<style scoped>
.tool-card {
  min-width: 0;
}
.tool-card:not(.change-card) > .call-details {
  position: relative;
  border: var(--situate-stroke-divider) solid transparent;
  border-radius: var(--situate-radius-control);
}
.tool-card:not(.change-card) > .call-details[open] {
  margin-block-end: var(--situate-space-2);
  border-color: var(--situate-line);
  box-shadow: 0 2px 0 var(--situate-paper);
}
.call-details[open] {
  background: color-mix(
    in srgb,
    var(--situate-surface) 60%,
    var(--situate-paper)
  );
}
.call-details > :deep(summary) {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-2);
  padding: var(--situate-space-2) var(--tool-rail-inset, var(--situate-space-3));
  min-height: 44px;
  font-size: var(--situate-text-caption);
  color: var(--situate-muted);
  border-radius: var(--situate-radius-inset);
  list-style: none;
}
.call-details > :deep(summary::-webkit-details-marker) {
  display: none;
}
.call-details[open] > :deep(summary) {
  border-end-start-radius: 0;
  border-end-end-radius: 0;
  border-block-end: var(--situate-stroke-divider) solid var(--situate-line);
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-ink);
}
.tool-icon {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: var(--situate-radius-inset);
}
.call-details[open] .tool-icon {
  background: var(--situate-surface);
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.tool-icon .situate-icon,
.tool-chevron {
  width: 16px;
  height: 16px;
}
.tool-chevron {
  rotate: -90deg;
}
.tool-chevron:dir(rtl) {
  rotate: 90deg;
}
.call-details[open] .tool-chevron {
  rotate: 0deg;
}
.tool-title {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--situate-space-1) var(--situate-space-2);
  min-width: 0;
  overflow-wrap: anywhere;
}
.tool-name {
  font-weight: var(--situate-weight-emphasis);
}
.plugin-name,
.tool-state {
  color: var(--situate-muted);
  font-size: var(--situate-text-label);
}
.tool-state {
  padding-inline: var(--situate-space-2);
  border-radius: var(--situate-radius-pill);
  background: var(--situate-paper);
}
.tool-state[data-state="running"] {
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.tool-state[data-state="failed"] {
  background: var(--situate-note);
  color: var(--situate-ink);
}
.batch-technical {
  font-size: var(--situate-text-caption);
  color: var(--situate-muted);
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.batch-technical > :deep(summary) {
  padding-inline: var(--situate-space-3);
}
.batch-technical :deep(.tool-content) {
  max-block-size: 22.5rem;
  overflow: auto;
}
@media (hover: hover) {
  .call-details:not([open]) > :deep(summary:hover) {
    background: var(--situate-paper);
    color: var(--situate-ink);
  }
}
@media (prefers-reduced-motion: no-preference) {
  .tool-chevron {
    transition: rotate var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
  .call-details[open] > :deep(.tool-content),
  .batch-technical[open] > :deep(.tool-content) {
    animation: unfold-tool var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
  @keyframes unfold-tool {
    from {
      opacity: 0;
      transform: translateY(-4px);
    }
  }
}
.change-card {
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
  overflow: hidden;
}
:deep(summary):focus:where(html:not([data-input-modality="pointer"]) *),
.batch-technical :deep(.tool-content:focus-visible) {
  outline: var(--situate-stroke-focus) solid
    var(--situate-accent-strong, var(--situate-cobalt));
  outline-offset: var(--situate-focus-offset);
}
</style>
