<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { formatDateTime, formatNumber, t } from "@situate/localization";
import {
  SituateButton,
  SituateIcon,
  SituateLoading,
  SituateSwitch,
} from "@situate/ui";
import type {
  DiagnosticIncident,
  IncidentHistory,
} from "../diagnostics/incidents";
import DiagnosticReportDialog from "../diagnostics/DiagnosticReportDialog.vue";
import ModelDiagnosticsSettings from "./ModelDiagnosticsSettings.vue";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { incidentReportEvidence } from "../errors/report";

const props = defineProps<{
  history: IncidentHistory;
  requested?: DiagnosticIncident;
  mobile?: boolean;
}>();
const native = isTauri();
const emit = defineEmits<{ reviewed: [] }>();
const id = useId();
const selected = ref<DiagnosticIncident>();
const historyTitle = ref<HTMLElement>();
const historyList = ref<HTMLElement>();
const incidentTitle = ref<HTMLElement>();
const reportButton = ref<InstanceType<typeof SituateButton>>();
const report = ref<{ evidence?: string }>();
const error = ref<"indicator" | "logFolder">();
const snapshot = computed(() => props.history.state.snapshot);
const detail = computed(
  () =>
    selected.value &&
    (snapshot.value?.incidents.find(({ id }) => id === selected.value?.id) ??
      selected.value),
);

function area(source: string) {
  switch (source) {
    case "vue":
    case "view":
      return t("diagnostics.areaWorkspace");
    case "conversation":
      return t("diagnostics.areaChats");
    case "task":
      return t("diagnostics.areaBackground");
    default:
      return t("diagnostics.areaApp");
  }
}
function title(source: string) {
  switch (source) {
    case "vue":
    case "view":
      return t("diagnostics.viewTitle");
    case "conversation":
      return t("diagnostics.conversationTitle");
    case "task":
      return t("diagnostics.backgroundTitle");
    case "script":
    case "resource":
    case "promise":
    case "command":
      return t("diagnostics.appTitle");
    default:
      return t("diagnostics.incidentTitle");
  }
}
const safeToken = (value: string | undefined) =>
  value && /^[A-Za-z0-9._+-]{1,96}$/u.test(value) ? value : undefined;
const technical = (value: string) =>
  safeToken(value) ?? t("diagnostics.unknown");
const dateTime = (time: number) => {
  const date = new Date(time);
  return Number.isFinite(date.getTime())
    ? { iso: date.toISOString(), local: formatDateTime(date) }
    : { local: t("diagnostics.unknown") };
};
const countLabel = (count: number) =>
  t("diagnostics.occurrences", { count: formatNumber(count) });
const relatedLabel = (count: number) =>
  t(count > 1 ? "diagnostics.latestRelated" : "diagnostics.related");
const rows = computed(
  () =>
    snapshot.value?.incidents.map((incident) => ({
      incident,
      time: dateTime(incident.occurredAt),
    })) ?? [],
);
const factsFor = (incident: DiagnosticIncident) => [
  { label: t("diagnostics.source"), value: technical(incident.source) },
  { label: t("diagnostics.code"), value: technical(incident.code) },
  { label: t("diagnostics.version"), value: technical(incident.appVersion) },
  ...(incident.count > 1
    ? [
        {
          label: t("diagnostics.firstSeen"),
          time: dateTime(incident.firstOccurredAt),
        },
      ]
    : []),
  {
    label: t(
      incident.count > 1 ? "diagnostics.lastSeen" : "diagnostics.occurred",
    ),
    time: dateTime(incident.occurredAt),
  },
];
const eventsFor = (incident: DiagnosticIncident) =>
  incident.events
    .map(
      ({
        occurredAt,
        event,
        component,
        action,
        outcome,
        code,
        errorType,
        scriptLine,
        scriptColumn,
      }) => {
        const location = Number.isSafeInteger(scriptLine)
          ? `app:${scriptLine}${Number.isSafeInteger(scriptColumn) ? `:${scriptColumn}` : ""}`
          : undefined;
        return {
          time: dateTime(occurredAt),
          label: [
            ...[event, component, action, outcome, code, errorType].map(
              safeToken,
            ),
            location,
          ]
            .filter(Boolean)
            .join(" · "),
        };
      },
    )
    .filter(({ label }) => label);
const facts = computed(() => (detail.value ? factsFor(detail.value) : []));
const events = computed(() => (detail.value ? eventsFor(detail.value) : []));

async function review(incident: DiagnosticIncident) {
  selected.value = incident;
  void props.history.markSeen(incident).catch(() => {});
  await nextTick();
  incidentTitle.value?.focus();
}
watch(
  () => props.requested,
  (incident) => {
    if (!incident) return;
    void review(incident);
    emit("reviewed");
  },
  { immediate: true },
);
void props.history.refresh();

async function back() {
  const previous = selected.value?.id;
  selected.value = undefined;
  void props.history.refresh();
  await nextTick();
  const row = Array.from(
    historyList.value?.querySelectorAll<HTMLButtonElement>("button") ?? [],
  ).find((button) => button.dataset.incident === previous);
  (row ?? historyTitle.value)?.focus();
}
async function toggle(event: Event) {
  const checkbox = event.currentTarget as HTMLInputElement;
  const enabled = checkbox.checked;
  checkbox.checked = snapshot.value?.indicatorEnabled ?? false;
  try {
    await props.history.setIndicator(enabled);
  } catch {
    error.value = "indicator";
  }
}
async function openLogFolder() {
  try {
    await invoke("diagnostics_open_log_folder");
  } catch {
    error.value = "logFolder";
  }
}
function openReport(incident: DiagnosticIncident) {
  const lines = [
    title(incident.source),
    ...factsFor(incident).map(
      (fact) =>
        `${fact.label}: ${fact.time?.iso ?? fact.value ?? fact.time?.local}`,
    ),
    ...(incident.count > 1 ? [countLabel(incident.count)] : []),
    "",
    `${relatedLabel(incident.count)}:`,
    ...(events.value.length
      ? events.value.map(
          ({ time, label }) => `${time.iso ?? time.local}  ${label}`,
        )
      : [t("diagnostics.noEvents")]),
  ];
  report.value = { evidence: incidentReportEvidence(lines) };
}
async function closeReport() {
  report.value = undefined;
  await nextTick();
  reportButton.value?.element?.focus();
}
</script>

<template>
  <div v-if="!detail">
    <div class="incident-header">
      <div>
        <h3 ref="historyTitle" tabindex="-1">{{ t("diagnostics.history") }}</h3>
        <p class="incident-meta">{{ t("diagnostics.localHistory") }}</p>
      </div>
      <SituateButton
        ref="reportButton"
        variant="secondary"
        @click="report = {}"
      >
        {{ t("diagnostics.reportBug") }}
      </SituateButton>
    </div>
    <div v-if="history.state.unavailable" class="incident-empty">
      <p>{{ t("diagnostics.unavailable") }}</p>
      <SituateButton variant="secondary" @click="history.refresh()">{{
        t("localization.retry")
      }}</SituateButton>
    </div>
    <SituateLoading
      v-else-if="!snapshot"
      placement="inline"
      pending
      :label="t('diagnostics.loading')"
    />
    <template v-else>
      <ul v-if="rows.length" ref="historyList" class="incident-list">
        <li v-for="{ incident, time } in rows" :key="incident.id">
          <SituateButton
            variant="ghost"
            class="incident-row"
            :data-incident="incident.id"
            @click="review(incident)"
          >
            <span class="incident-label">
              <strong>{{ title(incident.source) }}</strong>
              <span class="incident-meta">
                {{ area(incident.source) }} ·
                <time :datetime="time.iso">{{ time.local }}</time>
              </span>
            </span>
            <span v-if="incident.count > 1" class="incident-count">{{
              countLabel(incident.count)
            }}</span>
            <SituateIcon name="forward" class="incident-arrow" />
          </SituateButton>
        </li>
      </ul>
      <p v-else class="incident-empty">{{ t("diagnostics.empty") }}</p>
      <p v-if="snapshot.truncated" class="incident-meta">
        {{ t("diagnostics.truncated") }}
      </p>
    </template>
    <div class="setting-row incident-preference">
      <div>
        <label :for="`${id}-indicator`">{{ t("diagnostics.indicator") }}</label>
        <p :id="`${id}-indicator-help`">{{ t("diagnostics.indicatorHelp") }}</p>
      </div>
      <SituateSwitch
        :id="`${id}-indicator`"
        :aria-describedby="`${id}-indicator-help`"
        :checked="snapshot?.indicatorEnabled ?? false"
        :disabled="!snapshot || history.state.saving"
        @change="toggle"
      />
    </div>
    <SituateButton
      v-if="native && !mobile"
      variant="secondary"
      @click="openLogFolder"
    >
      {{ t("diagnostics.openLogFolder") }}
    </SituateButton>
    <ModelDiagnosticsSettings />
    <ErrorDialog
      v-if="error"
      :open="true"
      :message="
        error === 'indicator'
          ? t('diagnostics.indicatorFailed')
          : t('diagnostics.openLogFolderFailed')
      "
      @dismiss="error = undefined"
    />
  </div>
  <article v-else>
    <SituateButton variant="ghost" class="incident-back" @click="back">
      <SituateIcon name="back" />{{ t("diagnostics.history") }}
    </SituateButton>
    <div class="incident-intro">
      <h3 ref="incidentTitle" tabindex="-1">{{ title(detail.source) }}</h3>
      <p class="incident-meta">
        {{ area(detail.source)
        }}<template v-if="detail.count > 1">
          · {{ countLabel(detail.count) }}</template
        >
      </p>
      <SituateButton
        ref="reportButton"
        variant="secondary"
        @click="openReport(detail)"
        >{{ t("errorRecovery.report") }}</SituateButton
      >
    </div>
    <section class="incident-section" :aria-labelledby="`${id}-technical`">
      <h4 :id="`${id}-technical`">{{ t("diagnostics.technical") }}</h4>
      <dl class="incident-facts">
        <template v-for="fact in facts" :key="fact.label">
          <dt>{{ fact.label }}</dt>
          <dd>
            <time v-if="fact.time" :datetime="fact.time.iso">{{
              fact.time.local
            }}</time
            ><template v-else>{{ fact.value }}</template>
          </dd>
        </template>
      </dl>
    </section>
    <section class="incident-section" :aria-labelledby="`${id}-events`">
      <h4 :id="`${id}-events`">{{ relatedLabel(detail.count) }}</h4>
      <ol v-if="events.length" class="incident-events">
        <li v-for="(event, index) in events" :key="index">
          <time :datetime="event.time.iso">{{ event.time.local }}</time>
          <span>{{ event.label }}</span>
        </li>
      </ol>
      <p v-else class="incident-meta">{{ t("diagnostics.noEvents") }}</p>
    </section>
  </article>
  <DiagnosticReportDialog
    v-if="report"
    :evidence="report.evidence"
    @close="closeReport"
    @prepare-failed="closeReport"
  />
</template>

<style scoped>
.incident-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--situate-space-3);
  margin-bottom: var(--situate-space-3);
}
.incident-header p {
  margin: var(--situate-space-1) 0 0;
}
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
  gap: var(--situate-space-3);
  padding: var(--situate-space-3);
  text-align: start;
  border: 0;
  border-radius: var(--situate-radius-inset);
}
.incident-row:hover {
  background: var(--situate-paper);
}
.incident-label {
  flex: 1;
  display: grid;
  min-width: 0;
  gap: var(--situate-space-1);
}
.incident-meta,
.incident-count {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  font-weight: 400;
}
.incident-count {
  padding: var(--situate-space-1) var(--situate-space-2);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  text-align: end;
}
.incident-back {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-height: 44px;
  padding-inline: var(--situate-space-2);
}
.incident-arrow,
.incident-back svg {
  flex-shrink: 0;
  width: 14px;
}
.incident-empty {
  margin-block: var(--situate-space-4) 0;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-inset);
  padding: var(--situate-space-5) var(--situate-space-4);
  color: var(--situate-muted);
}
.incident-empty p {
  margin-top: 0;
}
.incident-preference {
  margin-top: var(--situate-space-6);
  border-top: 1px solid var(--situate-line);
  border-bottom: 0;
}
.incident-intro,
.incident-section {
  margin-top: var(--situate-space-4);
}
.incident-intro h3 {
  width: fit-content;
  font-size: var(--situate-text-lead);
  outline-offset: var(--situate-focus-offset);
}
.incident-intro .incident-meta {
  margin-top: var(--situate-space-1);
}
.incident-section {
  border-top: 1px solid var(--situate-line);
  padding-top: var(--situate-space-3);
}
.incident-section h4 {
  margin: 0 0 var(--situate-space-2);
}
.incident-facts {
  display: grid;
  grid-template-columns: minmax(80px, 112px) minmax(0, 1fr);
  gap: var(--situate-space-2) var(--situate-space-3);
  font-size: var(--situate-text-small);
}
.incident-facts dt,
.incident-events time {
  color: var(--situate-muted);
}
.incident-facts dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.incident-events li {
  display: grid;
  grid-template-columns: minmax(80px, 112px) minmax(0, 1fr);
  gap: var(--situate-space-3);
  padding-block: var(--situate-space-1);
  overflow-wrap: anywhere;
  font-size: var(--situate-text-small);
}
</style>
