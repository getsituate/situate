<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import {
  SituateButton,
  SituateCheckbox,
  SituateDisclosure,
  SituateIcon,
  SituateInfoButton,
  SituateRadio,
} from "../ui";
import {
  activityCopy as c,
  activityDevices,
  type PluginSchedule,
} from "./scheduled-activity";

const props = defineProps<{
  id: string;
  schedule: PluginSchedule;
  open: boolean;
  disabled?: boolean;
  unscheduled?: boolean;
}>();
const emit = defineEmits<{
  toggle: [];
  togglePause: [];
  change: [schedule: PluginSchedule];
}>();
const draft = ref<string[] | null>(null);
const announcement = ref("");
const editor = ref<HTMLFieldSetElement>();
const devicesButton = ref<InstanceType<typeof SituateButton>>();
const runs = ref<HTMLOListElement>();
const visibleRuns = ref(20);
function resetHistory(open: boolean) {
  if (!open) visibleRuns.value = 20;
}
watch(
  () => props.open,
  (open) => {
    if (open) return;
    resetHistory(false);
    draft.value = null;
    announcement.value = "";
  },
);

async function loadOlderRuns() {
  const firstAdded = visibleRuns.value;
  visibleRuns.value += 20;
  await nextTick();
  (runs.value?.children.item(firstAdded) as HTMLElement | null)?.focus();
}
function deviceName(id: string) {
  return activityDevices.find((device) => device.id === id)?.name ?? id;
}
async function editDevices() {
  draft.value = [...props.schedule.devices];
  announcement.value = "";
  await nextTick();
  editor.value?.focus();
}
function toggleDevice(id: string, checked: boolean) {
  if (!draft.value) return;
  draft.value = checked
    ? [...draft.value, id]
    : draft.value.filter((value) => value !== id);
}
async function cancelEditing() {
  draft.value = null;
  await nextTick();
  devicesButton.value?.focus();
}
function saveDevices() {
  if (!draft.value?.length) return;
  emit("change", {
    ...props.schedule,
    devices: activityDevices
      .filter((device) => draft.value?.includes(device.id))
      .map((device) => device.id),
  });
  announcement.value = c.devicesSaved;
  void cancelEditing();
}
</script>

<template>
  <li class="agenda-item" :class="{ 'agenda-item-held': unscheduled }">
    <SituateButton
      :id="id"
      class="agenda-trigger"
      variant="plain"
      :aria-labelledby="`${id}-title`"
      :aria-describedby="unscheduled ? undefined : `${id}-time`"
      :aria-expanded="open"
      :aria-controls="`${id}-detail`"
      @click="emit('toggle')"
    >
      <span :id="`${id}-title`">{{ schedule.title }}</span>
      <time v-if="!unscheduled" :id="`${id}-time`" :datetime="schedule.next">{{
        schedule.next.slice(11)
      }}</time>
      <SituateIcon name="chevron" class="agenda-chevron" />
    </SituateButton>
    <div :id="`${id}-detail`" :hidden="!open" class="agenda-detail">
      <template v-if="open">
        <div class="agenda-context">
          <p class="agenda-recurrence">
            {{ schedule.rule }}
            <abbr :title="c.timeZone">{{ c.timeZoneShort }}</abbr>
          </p>
          <SituateInfoButton
            :label="c.scheduleInfo"
            :text="schedule.description"
          />
        </div>
        <div class="agenda-actions" v-if="draft === null">
          <SituateButton
            v-if="!disabled"
            variant="ghost"
            size="small"
            @click="emit('togglePause')"
            >{{ schedule.paused ? c.resume : c.pause }}</SituateButton
          >
          <SituateButton
            ref="devicesButton"
            variant="secondary"
            size="small"
            @click="editDevices"
            >{{ c.devices }}</SituateButton
          >
        </div>
        <fieldset
          v-else
          ref="editor"
          tabindex="-1"
          class="agenda-devices"
          @keydown.esc.stop.prevent="cancelEditing"
        >
          <legend class="agenda-device-legend">{{ c.devices }}</legend>
          <div class="agenda-context agenda-device-heading">
            <span aria-hidden="true">{{ c.devices }}</span>
            <SituateInfoButton
              :label="c.deviceInfo"
              :text="schedule.multiple ? c.multipleDevices : c.singleDevice"
            />
          </div>
          <label v-for="device in activityDevices" :key="device.id">
            <SituateCheckbox
              v-if="schedule.multiple"
              :model-value="draft.includes(device.id)"
              @update:model-value="toggleDevice(device.id, $event)"
            />
            <SituateRadio
              v-else
              :name="`${id}-device`"
              :value="device.id"
              :model-value="draft[0]"
              @update:model-value="draft = [String($event)]"
            />
            <span class="agenda-device-name">
              {{ device.name }}
              <small v-if="device.current">{{ c.thisDevice }}</small>
            </span>
          </label>
          <div class="agenda-actions">
            <SituateButton
              variant="secondary"
              size="small"
              @click="cancelEditing"
              >{{ c.cancel }}</SituateButton
            >
            <SituateButton
              size="small"
              :disabled="!draft.length"
              @click="saveDevices"
              >{{ c.save }}</SituateButton
            >
          </div>
        </fieldset>
        <p role="status" class="agenda-feedback">{{ announcement }}</p>
        <SituateDisclosure
          :label="c.history"
          class="agenda-history"
          @update:open="resetHistory"
        >
          <ol v-if="schedule.runs.length" ref="runs">
            <li
              v-for="run in schedule.runs.slice(0, visibleRuns)"
              :key="`${run.when}-${run.device}`"
              tabindex="-1"
            >
              <div class="agenda-run-heading">
                <strong>{{ c.outcomes[run.status] }}</strong>
                <div class="agenda-run-when">
                  {{ run.when }} · {{ deviceName(run.device) }}
                </div>
              </div>
              <p>{{ run.result }}</p>
            </li>
          </ol>
          <p v-else>{{ c.neverRun }}</p>
          <SituateButton
            v-if="visibleRuns < schedule.runs.length"
            size="small"
            variant="secondary"
            class="agenda-load-runs"
            @click="loadOlderRuns"
            >{{ c.loadOlder }}</SituateButton
          >
        </SituateDisclosure>
      </template>
    </div>
  </li>
</template>

<style scoped>
.agenda-item {
  container: agenda-row / inline-size;
}
.agenda-item + .agenda-item {
  border-block-start: 1px solid var(--situate-line);
}
.agenda-trigger {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto auto;
  align-items: center;
  gap: var(--situate-space-3);
  width: 100%;
  min-height: var(--situate-target-min);
  border: 0;
  padding: var(--situate-space-2) 0;
  background: transparent;
  color: var(--situate-ink);
  font: inherit;
  font-size: var(--situate-text-body);
  line-height: 1.35;
  text-align: start;
  cursor: pointer;
}
.agenda-trigger[aria-expanded="true"] > span {
  color: var(--situate-violet-deep);
}
@media (hover: hover) {
  .agenda-trigger:hover > span {
    color: var(--situate-violet-deep);
  }
}
.agenda-trigger:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.agenda-item-held .agenda-trigger {
  grid-template-columns: minmax(0, 1fr) auto;
}
.agenda-trigger time {
  color: var(--situate-muted);
  font-variant-numeric: tabular-nums;
  font-size: var(--situate-text-small);
  white-space: nowrap;
}
.agenda-trigger span {
  font-weight: var(--situate-weight-emphasis);
  text-wrap: pretty;
  overflow-wrap: anywhere;
}
.agenda-chevron {
  width: 1rem;
  height: 1rem;
  color: var(--situate-muted);
  rotate: -90deg;
}
.agenda-chevron:dir(rtl) {
  rotate: 90deg;
}
.agenda-trigger[aria-expanded="true"] .agenda-chevron {
  rotate: 0deg;
}
.agenda-detail {
  padding-block-end: var(--situate-space-4);
  font-size: var(--situate-text-small);
}
.agenda-context {
  display: flex;
  align-items: center;
  overflow-wrap: anywhere;
}
.agenda-context > :first-child {
  min-inline-size: 0;
}
.agenda-context > :deep(.situate-info-button) {
  flex: none;
}
.agenda-context .agenda-recurrence {
  margin: 0;
}
.agenda-detail p {
  margin: 0 0 var(--situate-space-1);
  text-wrap: pretty;
  max-inline-size: 55ch;
}
.agenda-detail .agenda-recurrence,
.agenda-devices small {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
}
.agenda-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
  margin-block: var(--situate-space-1) var(--situate-space-4);
}
.agenda-actions button {
  min-height: var(--situate-target-min);
  max-inline-size: 100%;
  white-space: normal;
}
.agenda-feedback:empty {
  position: absolute;
}
.agenda-history {
  border-block-start: 1px solid var(--situate-line);
}
.agenda-history ol {
  margin: 0;
  padding: 0;
  list-style: none;
}
.agenda-history li {
  padding-block: var(--situate-space-3);
  overflow-wrap: anywhere;
}
.agenda-history li + li {
  border-block-start: 1px solid var(--situate-line);
}
.agenda-run-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  column-gap: var(--situate-space-4);
  row-gap: var(--situate-space-1);
  margin-block-end: var(--situate-space-1);
}
.agenda-run-when {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  font-variant-numeric: tabular-nums;
}
.agenda-load-runs {
  min-block-size: var(--situate-target-min);
  max-inline-size: 100%;
  white-space: normal;
}
.agenda-devices {
  min-inline-size: 0;
  margin: 0;
  border: 0;
  padding: 0;
}
.agenda-device-legend {
  position: absolute;
  width: 1px;
  height: 1px;
  clip-path: inset(50%);
  overflow: hidden;
}
.agenda-device-heading {
  font-weight: var(--situate-weight-emphasis);
}
.agenda-devices label {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  align-items: center;
  gap: var(--situate-space-2);
  min-height: var(--situate-target-min);
  padding-block: var(--situate-space-1);
  cursor: pointer;
}
.agenda-devices label :is(input[type="checkbox"], input[type="radio"]) {
  flex: none;
  inline-size: 1rem;
  block-size: 1rem;
  margin: 0;
}
.agenda-device-name {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: baseline;
  gap: 0 var(--situate-space-2);
  overflow-wrap: anywhere;
}
@container agenda-row (max-width: 21rem) {
  .agenda-item:not(.agenda-item-held) .agenda-trigger {
    grid-template-columns: minmax(0, 1fr) auto;
    grid-template-areas: "title arrow" "time arrow";
    row-gap: var(--situate-space-1);
  }
  .agenda-trigger time {
    grid-area: time;
  }
  .agenda-item:not(.agenda-item-held) .agenda-trigger span {
    grid-area: title;
  }
  .agenda-item:not(.agenda-item-held) .agenda-chevron {
    grid-area: arrow;
  }
}
@container agenda-row (max-width: 22rem) {
  .agenda-run-heading {
    flex-direction: column;
    align-items: start;
  }
}
</style>
