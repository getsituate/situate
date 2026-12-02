<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import {
  SituateButton,
  SituateDialog,
  SituateIcon,
  SituateTextarea,
} from "../ui";
import SituateSwitch from "../ui/SituateSwitch.vue";
import copy from "../localization/en.diagnostics.json";
import recovery from "../localization/en.error-recovery.json";
import {
  incidentDetails,
  isoTime,
  reportEvidence,
  shortTime,
  type DiagnosticsAction,
  type DiagnosticsState,
} from "./diagnostics";

const props = defineProps<{ state: DiagnosticsState }>();
const emit = defineEmits<{ action: [action: DiagnosticsAction] }>();
const id = useId();
const rows = computed(() =>
  props.state.history.map((item) => ({
    kind: item.kind,
    ...incidentDetails(item),
  })),
);
const selected = computed(() =>
  rows.value.find((row) => row.kind === props.state.selected),
);
const incidentTitle = ref<HTMLElement>();
const historyTitle = ref<HTMLElement>();
const historyList = ref<HTMLElement>();
const reportTitle = ref<HTMLElement>();
const reportButton = ref<InstanceType<typeof SituateButton>>();
const report = ref<{
  evidence: string;
  description: string;
  draft: boolean;
} | null>(null);
const reportBody = computed(() => {
  const current = report.value;
  if (!current) return "";
  const description = current.description.trim();
  return description
    ? `${description}\n\n${current.evidence}`
    : current.evidence;
});
const occurrences = (count: number) =>
  copy.occurrences.replace("{count}", String(count));

watch(
  () => props.state.selected,
  (kind, previous) => {
    if (!kind && previous) {
      const row = historyList.value?.querySelector<HTMLElement>(
        `[data-incident="${previous}"]`,
      );
      (row ?? historyTitle.value)?.focus();
    }
  },
  { flush: "post" },
);

function openReport() {
  if (!selected.value) return;
  reportButton.value?.element?.focus();
  report.value = {
    evidence: reportEvidence(selected.value),
    description: "",
    draft: false,
  };
}
function closeReport() {
  report.value = null;
  void nextTick(() => reportButton.value?.element?.focus());
}
function showDraft(draft: boolean) {
  if (!report.value) return;
  report.value.draft = draft;
  void nextTick(() => reportTitle.value?.focus());
}
defineExpose({ focusIncident: () => incidentTitle.value?.focus() });
</script>

<template>
  <div v-if="!selected" class="diagnostics-history">
    <h3 ref="historyTitle" tabindex="-1">{{ copy.history }}</h3>
    <p class="settings-section-help">{{ copy.localHistory }}</p>
    <ul v-if="rows.length" ref="historyList" class="incident-list">
      <li v-for="row in rows" :key="row.kind">
        <SituateButton
          variant="ghost"
          class="incident-row"
          :data-incident="row.kind"
          @click="emit('action', { type: 'review', kind: row.kind })"
        >
          <span class="incident-label">
            <strong>{{ row.title }}</strong>
            <span class="incident-meta"
              >{{ row.area }} ·
              <time :datetime="isoTime(row.last)">{{
                shortTime(row.last)
              }}</time></span
            >
          </span>
          <span v-if="row.count > 1" class="incident-count">{{
            occurrences(row.count)
          }}</span>
          <SituateIcon name="forward" class="incident-arrow" />
        </SituateButton>
      </li>
    </ul>
    <p v-else class="incident-empty">{{ copy.empty }}</p>
    <div class="setting-row incident-preference">
      <div>
        <label :for="`${id}-indicator`">{{ copy.indicatorPreference }}</label>
        <p :id="`${id}-indicator-help`">{{ copy.indicatorHelp }}</p>
      </div>
      <SituateSwitch
        :id="`${id}-indicator`"
        :aria-describedby="`${id}-indicator-help`"
        :model-value="state.indicator"
        @update:model-value="
          emit('action', { type: 'indicator', enabled: $event })
        "
      />
    </div>
  </div>
  <article v-else class="incident-detail">
    <SituateButton
      variant="ghost"
      class="incident-back"
      @click="emit('action', { type: 'history' })"
    >
      <SituateIcon name="back" />{{ copy.back }}
    </SituateButton>
    <div class="incident-intro">
      <h3 ref="incidentTitle" tabindex="-1">{{ selected.title }}</h3>
      <p class="incident-meta">
        {{ selected.area
        }}<template v-if="selected.count > 1">
          · {{ occurrences(selected.count) }}</template
        >
      </p>
      <p>{{ selected.summary }}</p>
      <SituateButton
        ref="reportButton"
        variant="secondary"
        @click="openReport"
        >{{ recovery.report }}</SituateButton
      >
    </div>
    <section class="incident-section" :aria-labelledby="`${id}-technical`">
      <h4 :id="`${id}-technical`">{{ copy.technical }}</h4>
      <dl class="incident-facts">
        <template v-for="fact in selected.facts" :key="fact.label">
          <dt>{{ fact.label }}</dt>
          <dd :class="{ 'incident-code': fact.label === copy.code }">
            {{ fact.value }}
          </dd>
        </template>
      </dl>
    </section>
    <section class="incident-section" :aria-labelledby="`${id}-events`">
      <h4 :id="`${id}-events`">
        {{ selected.count > 1 ? copy.latestRelated : copy.related }}
      </h4>
      <ol class="incident-events">
        <li v-for="event in selected.events" :key="event.time">
          <time :datetime="isoTime(event.time)"
            >{{ isoTime(event.time).slice(11, 19) }} UTC</time
          >
          <span>{{ event.label }}</span>
        </li>
      </ol>
    </section>
    <SituateDialog
      :open="!!report"
      :aria-labelledby="`${id}-report-title`"
      class="incident-report"
      @cancel.prevent="closeReport"
    >
      <template v-if="report" #header>
        <h3 :id="`${id}-report-title`" ref="reportTitle" tabindex="-1">
          {{ report.draft ? recovery.draftTitle : recovery.reportTitle }}
        </h3>
      </template>
      <template v-if="report">
        <p v-if="report.draft">{{ recovery.draftBody }}</p>
        <dl class="incident-facts incident-envelope">
          <dt>{{ recovery.to }}</dt>
          <dd>{{ recovery.recipient }}</dd>
          <dt>{{ copy.subjectLabel }}</dt>
          <dd>{{ recovery.subject }}</dd>
        </dl>
        <template v-if="!report.draft">
          <label :for="`${id}-description`">{{ recovery.description }}</label>
          <SituateTextarea
            :id="`${id}-description`"
            v-model="report.description"
            autofocus
            maxlength="2000"
            rows="2"
          />
        </template>
        <h4>{{ recovery.reportText }}</h4>
        <pre data-dialog-document class="incident-report-text">{{
          reportBody
        }}</pre>
      </template>
      <template v-if="report" #actions>
        <template v-if="report.draft">
          <SituateButton variant="secondary" @click="showDraft(false)">{{
            recovery.back
          }}</SituateButton>
          <SituateButton @click="closeReport">{{
            recovery.close
          }}</SituateButton>
        </template>
        <template v-else>
          <SituateButton variant="secondary" @click="closeReport">{{
            copy.cancel
          }}</SituateButton>
          <SituateButton @click="showDraft(true)">{{
            recovery.email
          }}</SituateButton>
        </template>
      </template>
    </SituateDialog>
  </article>
</template>

<style scoped>
.incident-list,
.incident-events {
  list-style: none;
  padding: 0;
  margin: 0;
}
.incident-list > li + li {
  border-top: 1px solid var(--situate-line);
}
.incident-row {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: 12px;
  padding: 12px;
  text-align: start;
  border: 0;
  background: transparent;
  color: inherit;
  border-radius: 8px;
}
.incident-row:hover {
  background: var(--situate-paper);
}
.incident-label {
  flex: 1;
  display: grid;
  min-width: 0;
  gap: 4px;
}
.incident-label strong {
  font-weight: 650;
}
.incident-meta,
.incident-count {
  color: var(--situate-muted);
  font-size: 13px;
  font-weight: 400;
}
.incident-count {
  padding: 2px 8px;
  border-radius: 20px;
  background: var(--situate-paper);
  white-space: nowrap;
}
.incident-back {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 44px;
  padding: 6px 12px;
  margin-inline-start: -8px;
}
.incident-arrow,
.incident-back svg {
  flex-shrink: 0;
  width: 14px;
}
.incident-empty {
  margin: 16px 0 0;
  border: 1px solid var(--situate-line);
  border-radius: 12px;
  padding: 24px 16px;
  color: var(--situate-muted);
}
.incident-preference {
  margin-top: 24px;
  border-top: 1px solid var(--situate-line);
  border-bottom: 0;
}
.incident-preference p {
  max-width: 50ch;
}
.incident-intro {
  margin-top: 12px;
}
.incident-intro h3 {
  width: fit-content;
  font-size: var(--situate-text-lead);
  outline-offset: var(--situate-focus-offset);
}
.incident-intro .incident-meta {
  margin: 4px 0 0;
}
.incident-intro p {
  max-width: 56ch;
}
.incident-section {
  border-top: 1px solid var(--situate-line);
  margin-top: 20px;
  padding-top: 12px;
}
.incident-facts {
  display: grid;
  grid-template-columns: minmax(80px, 112px) minmax(0, 1fr);
  gap: 8px 12px;
  margin: 12px 0 0;
  font-size: 14px;
}
.incident-facts dt,
.incident-events time {
  color: var(--situate-muted);
}
.incident-facts dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.incident-code,
.incident-events time,
.incident-report-text {
  font-family: var(--situate-font-mono, monospace);
}
.incident-events li {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: 12px;
  padding: 6px 0;
  font-size: 14px;
}
.incident-envelope {
  grid-template-columns: max-content minmax(0, 1fr);
  margin: 0 0 16px;
}
.incident-report label {
  display: block;
  margin-bottom: 6px;
}
.incident-report-text {
  margin: 0;
  padding: 12px;
  border-radius: 8px;
  background: var(--situate-paper);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-size: 12px;
}
@media (max-width: 420px) {
  .incident-row {
    gap: 8px;
    padding-inline: 4px;
  }
}
</style>
