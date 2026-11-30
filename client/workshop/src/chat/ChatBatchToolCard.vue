<script setup lang="ts">
import { SituateDisclosure, SituateIcon } from "../ui";
import type { Call } from "./model";
import { historyCopy } from "./work-history";
import WorkHistoryToolDetails from "./WorkHistoryToolDetails.vue";

withDefaults(defineProps<{ call: Call; locale?: "en" | "de" }>(), {
  locale: "en",
});
</script>

<template>
  <article v-if="call.batchFiles?.length" class="batch-tool-card">
    <SituateDisclosure class="batch-files">
      <template #label>
        <strong>{{
          historyCopy[locale][
            call.batchFiles.length === 1 ? "fileOne" : "fileMany"
          ].replace("{count}", String(call.batchFiles.length))
        }}</strong>
        <span class="batch-state">{{
          historyCopy[locale][call.state === "error" ? "failed" : "completed"]
        }}</span>
      </template>
      <ul>
        <li v-for="file in call.batchFiles" :key="file.path">
          <SituateDisclosure>
            <template #label>
              <SituateIcon name="notes" class="batch-file-icon" />
              {{ file.path }}
            </template>
            <pre>{{ file.text }}</pre>
          </SituateDisclosure>
        </li>
      </ul>
      <SituateDisclosure
        class="batch-technical"
        :label="historyCopy[locale].technicalDetails"
      >
        <WorkHistoryToolDetails
          :call="call"
          :locale="locale"
          :aria-label="historyCopy[locale].technicalDetails"
          role="region"
          tabindex="0"
        />
      </SituateDisclosure>
    </SituateDisclosure>
  </article>
</template>

<style scoped>
.batch-tool-card {
  margin-block: var(--situate-space-4);
  min-width: 0;
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
  overflow-wrap: anywhere;
}
.batch-files > :deep(summary),
.batch-technical > :deep(summary) {
  padding-inline: var(--situate-space-3);
  font-size: var(--situate-text-caption);
}
.batch-files[open] > :deep(summary) {
  background: var(--situate-lilac);
  border-end-start-radius: 0;
  border-end-end-radius: 0;
}
.batch-state {
  margin-inline-start: var(--situate-space-2);
  color: var(--situate-muted);
  font-size: 0.75rem;
}
ul {
  margin: 0;
  padding: 0 var(--situate-space-3);
  list-style: none;
}
li + li,
.batch-technical {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
li :deep(summary) {
  font-size: var(--situate-text-caption);
}
.batch-file-icon {
  display: inline-block;
  vertical-align: -0.2em;
  width: 15px;
  height: 15px;
  margin-inline-end: var(--situate-space-1);
}
pre {
  margin: 0 var(--situate-space-3) var(--situate-space-3);
  font: var(--situate-text-small) / var(--situate-leading-body)
    var(--situate-font-body);
  white-space: pre-wrap;
}
.batch-technical[open] {
  background: var(--situate-paper);
  border-radius: 0 0 var(--situate-radius-control) var(--situate-radius-control);
}
.batch-technical :deep(.history-call-data) {
  max-block-size: 22.5rem;
  overflow: auto;
}
.batch-technical :deep(.history-call-data:focus-visible) {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
</style>
