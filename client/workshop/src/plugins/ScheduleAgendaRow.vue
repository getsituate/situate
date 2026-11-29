<script setup lang="ts">
import { nextTick, ref } from "vue";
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

function deviceName(id: string) {
  return activityDevices.find((device) => device.id === id)?.name ?? id;
}
function toggle() {
  draft.value = null;
  announcement.value = "";
  emit("toggle");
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
  <li
    class="agenda-item"
    :class="{ 'agenda-item-held': unscheduled, 'agenda-item-open': open }"
  >
    <button
      :id="id"
      class="agenda-trigger"
      type="button"
      :aria-labelledby="`${id}-title`"
      :aria-describedby="unscheduled ? undefined : `${id}-time`"
      :aria-expanded="open"
      :aria-controls="`${id}-detail`"
      @click="toggle"
    >
      <time v-if="!unscheduled" :id="`${id}-time`" :datetime="schedule.next">{{
        schedule.next.slice(11)
      }}</time>
      <span :id="`${id}-title`">{{ schedule.title }}</span>
      <SituateIcon name="chevron" class="agenda-chevron" />
    </button>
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
            <span>{{ device.name }}</span>
            <small v-if="device.current">{{ c.thisDevice }}</small>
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
        <SituateDisclosure :label="c.history" class="agenda-history">
          <ol v-if="schedule.runs.length">
            <li v-for="run in schedule.runs" :key="`${run.when}-${run.device}`">
              <strong>{{ c.outcomes[run.status] }}</strong>
              <div class="agenda-recurrence">
                {{ run.when }} · {{ deviceName(run.device) }}
              </div>
              <p>{{ run.result }}</p>
            </li>
          </ol>
          <p v-else>{{ c.neverRun }}</p>
        </SituateDisclosure>
      </template>
    </div>
  </li>
</template>

<style scoped>
.agenda-item {
  border-block-start: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-note);
}
.agenda-item:not(.agenda-item-open) {
  border-radius: 0;
}
.agenda-item-open {
  border-color: transparent;
  border-end-start-radius: var(--situate-radius-small);
  background: var(--situate-accent-soft, var(--situate-lilac));
}
@media (hover: hover) {
  .agenda-item:not(.agenda-item-open) .agenda-trigger:hover {
    background: var(--situate-paper);
  }
}
.agenda-trigger {
  display: grid;
  grid-template-columns: 3rem minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-3);
  width: 100%;
  min-height: var(--situate-target-min);
  border: 0;
  border-radius: var(--situate-radius-note);
  padding: var(--situate-space-3);
  background: transparent;
  color: var(--situate-ink);
  font: inherit;
  font-size: var(--situate-text-small);
  line-height: 1.4;
  text-align: start;
  cursor: pointer;
}
.agenda-trigger:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: -2px;
}
.agenda-item-held .agenda-trigger {
  grid-template-columns: minmax(0, 1fr) auto;
  padding-inline: var(--situate-space-2);
}
.agenda-trigger time {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  font-variant-numeric: tabular-nums;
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
  padding-inline: calc(3rem + 2 * var(--situate-space-3)) var(--situate-space-3);
  padding-block-end: var(--situate-space-2);
  font-size: var(--situate-text-small);
}
.agenda-context {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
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
.agenda-item-held .agenda-detail {
  padding-inline: var(--situate-space-2);
}
.agenda-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-1) var(--situate-space-2);
  margin-block: var(--situate-space-1) var(--situate-space-2);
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
  padding: var(--situate-space-2);
}
.agenda-history li + li {
  border-block-start: 1px solid var(--situate-line);
}
.agenda-devices {
  min-width: 0;
  margin: var(--situate-space-1) 0 var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-control);
  padding: 0 var(--situate-space-4) var(--situate-space-2);
  background: var(--situate-surface);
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
.agenda-devices .agenda-actions {
  justify-content: flex-end;
  margin-block-start: var(--situate-space-3);
}
.agenda-devices label {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-1) var(--situate-space-2);
  min-height: var(--situate-target-min);
  border-block-end: 1px solid var(--situate-line);
  cursor: pointer;
}
.agenda-devices label :is(input[type="checkbox"], input[type="radio"]) {
  flex: none;
  inline-size: 1rem;
  block-size: 1rem;
  margin: 0;
}
.agenda-devices small {
  margin-inline-start: auto;
}
@container (max-width: 520px) {
  .agenda-detail {
    padding-inline: var(--situate-space-3);
  }
}
</style>
