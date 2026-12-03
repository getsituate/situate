<script setup lang="ts">
import { computed } from "vue";
import { SituateDisclosure, SituateIcon } from "@situate/ui";
import { t } from "@situate/localization";
import type { ToolView } from "./transcript";
import {
  skillIdentity,
  toolCategoryIcon,
  type ToolCategory,
} from "./work-history";
import ChatToolCard from "./ChatToolCard.vue";
const props = defineProps<{
  calls: ToolView[];
  category: ToolCategory;
  scope: string;
}>();
const isComplete = (call: ToolView) =>
  ["completed", "succeeded"].includes(call.state);
const complete = computed(() => props.calls.every(isComplete));
const loadedSkills = computed(() => props.calls.filter(isComplete));
const skillNames = computed(() => {
  if (props.category !== "skill") return [];
  const calls = loadedSkills.value.length ? loadedSkills.value : props.calls;
  return [
    ...new Map(
      calls.map((call) => {
        const { id, name } = skillIdentity(call);
        return [id ?? call.key, name ?? t("chat.skill")] as const;
      }),
    ).values(),
  ];
});
const paths = computed(() =>
  props.calls.map((call) =>
    call.args &&
    typeof call.args === "object" &&
    "path" in call.args &&
    typeof call.args.path === "string" &&
    call.args.path.trim()
      ? call.args.path
      : undefined,
  ),
);
const label = computed(() => {
  if (props.category === "skill") {
    if (!loadedSkills.value.length) return t("chat.historySkills");
    return skillNames.value.length === 1
      ? t("chat.historySkillLoaded")
      : t("chat.historySkillsLoaded", { count: skillNames.value.length });
  }
  if (props.category === "web")
    return t("chat.historyWebFetches", { count: props.calls.length });
  if (
    props.category === "read" &&
    complete.value &&
    paths.value.every((path) => path !== undefined)
  )
    return new Set(paths.value).size === 1
      ? t("chat.historyReadFile")
      : t("chat.historyReadFiles", { count: new Set(paths.value).size });
  if (complete.value && props.category === "search")
    return props.calls.length === 1
      ? t("chat.historySearchedSource")
      : t("chat.historySearchedSources", { count: props.calls.length });
  if (complete.value && props.category === "other")
    return props.calls.length === 1
      ? t("chat.historyUsedTool")
      : t("chat.historyUsedTools", { count: props.calls.length });
  if (props.category === "read")
    return props.calls.length === 1
      ? t("chat.historyFileRead")
      : t("chat.historyFileReads", { count: props.calls.length });
  if (props.category === "search")
    return props.calls.length === 1
      ? t("chat.historySearch")
      : t("chat.historySearches", { count: props.calls.length });
  return props.calls.length === 1
    ? t("chat.historyToolCall")
    : t("chat.historyToolCalls", { count: props.calls.length });
});
const state = computed(() =>
  props.calls.some((call) => ["failed", "error"].includes(call.state))
    ? t("chat.failed")
    : props.calls.some((call) =>
          ["running", "started", "pending", "intent"].includes(call.state),
        )
      ? t("chat.running")
      : props.calls.some((call) =>
            ["cancelled", "aborted", "interrupted"].includes(call.state),
          )
        ? t("chat.interrupted")
        : "",
);
</script>
<template>
  <SituateDisclosure
    class="history-group"
    :class="category === 'skill' ? 'history-skills' : 'history-tools'"
    custom-indicator
  >
    <template #label>
      <SituateIcon :name="toolCategoryIcon[category]" />
      <span v-if="category === 'skill'" class="skill-summary">
        <strong>{{ label }}</strong>
        <span class="skill-names" data-localization-content="identity">{{
          skillNames.join(" · ")
        }}</span>
      </span>
      <span v-else>{{ label }}</span>
      <span v-if="state" class="group-state">{{ state }}</span>
      <span class="history-chevron" aria-hidden="true" />
    </template>
    <div class="history-calls">
      <ChatToolCard
        v-for="call in calls"
        :key="call.key"
        :call="call"
        :scope="scope"
      />
    </div>
  </SituateDisclosure>
</template>
<style scoped>
.history-group {
  margin: var(--situate-space-1) 0;
  min-width: 0;
  color: var(--situate-muted);
}
.history-group > :deep(summary) {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-height: 44px;
  list-style: none;
  border-radius: var(--situate-radius-tight);
  padding: var(--situate-space-1) var(--situate-space-1-5);
  cursor: pointer;
  font-size: var(--situate-text-caption);
  overflow-wrap: anywhere;
}
.skill-summary {
  display: grid;
  min-width: 0;
}
.skill-names {
  font-size: var(--situate-text-fine);
}
.history-group > :deep(summary::-webkit-details-marker) {
  display: none;
}
.history-chevron::before {
  content: "›";
}
.history-chevron {
  display: inline-block;
  font-size: var(--situate-text-subheading);
  line-height: 1;
  margin-inline-start: var(--situate-space-0-5);
}
@media (prefers-reduced-motion: no-preference) {
  .history-chevron {
    transition: transform var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
}
.history-group[open] > :deep(summary) > .history-chevron {
  transform: rotate(90deg);
}
.history-group > :deep(summary svg) {
  width: 16px;
  height: 16px;
  flex-shrink: 0;
}
.history-calls {
  --tool-rail-inset: var(--situate-space-3);
  margin-inline-start: calc(var(--situate-space-1-5) + 8px);
  padding-inline-start: var(--tool-rail-inset);
  border-inline-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.history-calls
  :deep(.tool-card:not(.change-card) > .call-details[open]::before) {
  content: "";
  position: absolute;
  inset-block-start: 22px;
  inset-inline-end: 100%;
  inline-size: calc(var(--tool-rail-inset) + var(--situate-stroke-divider));
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
  pointer-events: none;
}
@container (max-width: 420px) {
  .history-calls {
    --tool-rail-inset: var(--situate-space-2);
  }
}
.group-state {
  margin-inline-start: auto;
  font-size: var(--situate-text-fine);
}
@media (hover: hover) {
  .history-group > :deep(summary:hover) {
    background: var(--situate-paper);
  }
}
.history-group > :deep(summary):focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
  border-radius: var(--situate-radius-tight);
}
</style>
