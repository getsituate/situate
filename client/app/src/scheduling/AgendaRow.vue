<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import { preferences, t } from "@situate/localization";
import {
  SituateButton,
  SituateCheckbox,
  SituateIcon,
  SituateInfoButton,
  SituateRadio,
} from "@situate/ui";
import RunHistory from "./RunHistory.vue";
import {
  ruleLabel,
  statusLabel,
  timeLabel,
  type Change,
  type Device,
  type ScheduleRow,
} from "./model";

const props = defineProps<{
  workspaceId: string;
  row: ScheduleRow;
  devices: Device[];
  currentDevice: string;
  open: boolean;
  busy: boolean;
  starting: boolean;
  held?: boolean;
}>();
const emit = defineEmits<{
  toggle: [];
  runNow: [];
  change: [Change, (ok: boolean) => void];
  conversation: [string];
  error: [unknown];
}>();
const id = useId();
const draft = ref<string[] | null>(null);
const editor = ref<HTMLElement>();
const edit = ref<InstanceType<typeof SituateButton>>();
const canRun = computed(
  () =>
    !props.row.unavailable &&
    props.row.runVersion !== null &&
    props.row.rule.kind !== "once",
);
const assignedHere = computed(() =>
  props.row.devices.includes(props.currentDevice),
);
const runPending = computed(() => props.starting || props.row.runningHere);
const deviceNotice = computed(() => {
  const names = props.devices
    .filter((device) => props.row.devices.includes(device.id))
    .map((device) => device.name);
  return names.length
    ? t("scheduling.runsOnDevices", {
        devices: new Intl.ListFormat(preferences.value.language).format(names),
      })
    : t("scheduling.unassigned");
});
const runStatus = computed(() => {
  if (props.row.runningHere) return t("scheduling.running");
  if (props.starting) return t("scheduling.startingRun");
  const run = props.row.runs.find(
    (run) => run.manual && run.device === props.currentDevice,
  );
  return run ? statusLabel(run.status) : "";
});
watch(
  () => props.open,
  () => {
    draft.value = null;
  },
);

async function editDevices() {
  draft.value = [...props.row.devices];
  await nextTick();
  editor.value?.focus();
}
async function closeDevices() {
  draft.value = null;
  await nextTick();
  edit.value?.focus();
}
function changeDevices(id: string, value: boolean) {
  const current = draft.value ?? [];
  draft.value = value
    ? [...current, id]
    : current.filter((device) => device !== id);
}
function save() {
  if (!draft.value?.length) return;
  emit(
    "change",
    {
      operation: "devices",
      plugin: props.row.plugin,
      schedule: props.row.id,
      devices: [...draft.value],
    },
    (ok) => {
      if (ok) void closeDevices();
    },
  );
}
function runNow(event: MouseEvent) {
  if (event.detail <= 1 && !runPending.value && !props.busy) emit("runNow");
}
function pause() {
  emit(
    "change",
    {
      operation: "pause",
      plugin: props.row.plugin,
      schedule: props.row.id,
      paused: !props.row.paused,
    },
    () => {},
  );
}
</script>

<template>
  <li class="activity-item" :class="{ held }">
    <SituateButton
      variant="plain"
      class="activity-trigger"
      :aria-labelledby="`${id}-title`"
      :aria-describedby="!held && row.next !== null ? `${id}-time` : undefined"
      :aria-expanded="open"
      :aria-controls="`${id}-content`"
      @click="emit('toggle')"
    >
      <span
        :id="`${id}-title`"
        class="activity-row-title"
        data-localization-content="user"
        >{{ row.title }}</span
      >
      <time
        v-if="!held && row.next !== null"
        :id="`${id}-time`"
        :datetime="new Date(row.next).toISOString()"
        >{{ timeLabel(row.next) }}</time
      >
      <SituateIcon name="chevron" class="activity-chevron" />
    </SituateButton>
    <div :id="`${id}-content`" class="activity-detail" :hidden="!open">
      <template v-if="open">
        <div class="activity-context">
          <span>{{ ruleLabel(row.rule) }}</span>
          <SituateInfoButton
            v-if="row.description"
            :label="t('scheduling.scheduleInfo')"
            :text="row.description"
          />
        </div>
        <p
          v-if="canRun && !assignedHere && !draft"
          class="activity-device-notice"
        >
          {{ deviceNotice }}
        </p>
        <div v-if="!draft" class="activity-actions">
          <SituateButton
            v-if="canRun && (assignedHere || runPending)"
            class="activity-run"
            size="small"
            :aria-disabled="runPending || busy || undefined"
            @keydown.enter="$event.repeat && $event.preventDefault()"
            @click="runNow"
            >{{
              t(
                row.runningHere
                  ? "scheduling.runningRun"
                  : starting
                    ? "scheduling.startingRun"
                    : "scheduling.runNow",
              )
            }}</SituateButton
          >
          <SituateButton
            v-if="!row.unavailable"
            variant="ghost"
            size="small"
            :busy="busy"
            @click="pause"
            >{{
              t(row.paused ? "scheduling.resume" : "scheduling.pause")
            }}</SituateButton
          >
          <SituateButton
            ref="edit"
            variant="secondary"
            size="small"
            @click="editDevices"
            >{{ t("scheduling.devices") }}</SituateButton
          >
          <span
            role="status"
            class="activity-run-status"
            :class="{ 'activity-visually-hidden': runPending || !runStatus }"
            >{{ runStatus }}</span
          >
        </div>
        <fieldset
          v-else
          ref="editor"
          class="activity-devices"
          tabindex="-1"
          @keydown.esc.stop.prevent="closeDevices"
        >
          <legend class="activity-visually-hidden">
            {{ t("scheduling.devices") }}
          </legend>
          <div class="activity-context">
            <strong aria-hidden="true">{{ t("scheduling.devices") }}</strong>
            <SituateInfoButton
              :label="t('scheduling.deviceInfo')"
              :text="
                t(
                  row.allowMultipleDevices
                    ? 'scheduling.onSelectedDevices'
                    : 'scheduling.onOneDevice',
                )
              "
            />
          </div>
          <label
            v-for="(device, index) in devices"
            :key="device.id"
            :for="`${id}-device-${index}`"
          >
            <SituateCheckbox
              v-if="row.allowMultipleDevices"
              :id="`${id}-device-${index}`"
              :model-value="draft.includes(device.id)"
              @update:model-value="changeDevices(device.id, $event)"
            />
            <SituateRadio
              v-else
              :id="`${id}-device-${index}`"
              :name="`${id}-devices`"
              :value="device.id"
              :model-value="draft[0]"
              @update:model-value="draft = [String($event)]"
            />
            <span class="activity-device-name">
              <span data-localization-content="user">{{ device.name }}</span>
              <small v-if="device.id === currentDevice">{{
                t("scheduling.currentDevice")
              }}</small>
            </span>
          </label>
          <div class="activity-actions">
            <SituateButton
              variant="secondary"
              size="small"
              :disabled="busy"
              @click="closeDevices"
              >{{ t("scheduling.cancel") }}</SituateButton
            >
            <SituateButton
              size="small"
              :disabled="!draft.length"
              :busy="busy"
              @click="save"
              >{{ t("scheduling.save") }}</SituateButton
            >
          </div>
        </fieldset>
        <RunHistory
          :workspace-id="workspaceId"
          :row="row"
          :devices="devices"
          @conversation="emit('conversation', $event)"
          @error="emit('error', $event)"
        />
      </template>
    </div>
  </li>
</template>

<style scoped>
.activity-item {
  container: activity-row / inline-size;
}
.activity-item + .activity-item {
  border-block-start: 1px solid var(--situate-line);
}
.activity-trigger {
  display: grid;
  inline-size: 100%;
  min-block-size: var(--situate-target-min);
  align-items: center;
  grid-template-columns: minmax(0, 1fr) auto auto;
  gap: var(--situate-space-3);
  padding: var(--situate-space-2) 0;
  border: 0;
  background: transparent;
  color: var(--situate-ink);
  font: inherit;
  font-size: var(--situate-text-body);
  font-weight: var(--situate-weight-emphasis);
  line-height: 1.35;
  text-align: start;
  cursor: pointer;
  overflow-wrap: anywhere;
}
.held .activity-trigger {
  grid-template-columns: minmax(0, 1fr) auto;
}
.activity-trigger time {
  color: var(--situate-muted);
  font-variant-numeric: tabular-nums;
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-body);
  white-space: nowrap;
}
.activity-chevron {
  inline-size: 1rem;
  block-size: 1rem;
  rotate: -90deg;
  color: var(--situate-muted);
}
.activity-chevron:dir(rtl) {
  rotate: 90deg;
}
.activity-trigger[aria-expanded="true"] .activity-chevron {
  rotate: 0deg;
}
.activity-trigger:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.activity-trigger[aria-expanded="true"] .activity-row-title {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
@media (hover: hover) {
  .activity-trigger:hover .activity-row-title {
    color: var(--situate-accent-strong, var(--situate-violet-deep));
  }
}
.activity-detail {
  padding-block-end: var(--situate-space-4);
  font-size: var(--situate-text-small);
}
.activity-context,
.activity-actions {
  display: flex;
  align-items: center;
}
.activity-context {
  overflow-wrap: anywhere;
}
.activity-context > :first-child {
  min-inline-size: 0;
}
.activity-context > :deep(.situate-info-button) {
  flex: none;
}
.activity-context span,
.activity-devices small {
  color: var(--situate-muted);
}
.activity-actions {
  flex-wrap: wrap;
  gap: var(--situate-space-2);
  margin-block: var(--situate-space-1) var(--situate-space-4);
}
.activity-actions :deep(> button) {
  max-inline-size: 100%;
  white-space: normal;
}
.activity-actions :deep(> .activity-run[aria-disabled="true"]) {
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-ink);
  border-color: transparent;
  cursor: default;
}
.activity-run-status,
.activity-device-notice {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  overflow-wrap: anywhere;
}
.activity-run-status {
  align-self: center;
}
.activity-device-notice {
  margin-block: var(--situate-space-1) 0;
}
.activity-visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  clip-path: inset(50%);
  overflow: hidden;
}
.activity-devices {
  min-inline-size: 0;
  border: 0;
  padding: 0;
  margin: 0;
}
.activity-devices label {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  align-items: center;
  min-block-size: var(--situate-target-min);
  gap: var(--situate-space-2);
  padding-block: var(--situate-space-1);
  cursor: pointer;
}
.activity-device-name {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: baseline;
  gap: 0 var(--situate-space-2);
  overflow-wrap: anywhere;
}
@container activity-row (max-width: 21rem) {
  .activity-item:not(.held) .activity-trigger {
    grid-template-columns: minmax(0, 1fr) auto;
    grid-template-areas: "title arrow" "time arrow";
    row-gap: var(--situate-space-1);
  }
  .activity-trigger time {
    grid-area: time;
  }
  .activity-item:not(.held) .activity-row-title {
    grid-area: title;
  }
  .activity-item:not(.held) .activity-chevron {
    grid-area: arrow;
  }
}
</style>
