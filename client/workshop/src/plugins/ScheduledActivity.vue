<script setup lang="ts">
import { computed, nextTick, ref, useId } from "vue";
import deskCalendar from "../brand/assets/desk-calendar.svg";
import {
  SituateButton,
  SituateDialog,
  SituateDisclosure,
  SituateEmptyState,
} from "../ui";
import type { Plugin } from "./model";
import ScheduleAgendaRow from "./ScheduleAgendaRow.vue";
import {
  activityCopy as c,
  activityToday,
  activityTomorrow,
  exceptionLabel,
  formatActivityDate,
  formatActivityTime,
  type PluginSchedule,
  type ScheduledRun,
} from "./scheduled-activity";

const props = defineProps<{
  schedules: PluginSchedule[];
  plugins: Plugin[];
  startRun: (id: string) => string | undefined;
}>();
const emit = defineEmits<{ change: [schedule: PluginSchedule] }>();
const id = useId();
const selected = ref("");
const pausedOpen = ref(false);
const announcement = ref("");
const startError = ref("");
function runNow(schedule: PluginSchedule) {
  startError.value = props.startRun(schedule.id) ?? "";
}
const rows = computed(() =>
  props.schedules.flatMap((schedule) => {
    const plugin = props.plugins.find((item) => item.id === schedule.plugin);
    return plugin
      ? [{ schedule, disabled: !plugin.enabled || plugin.blocked }]
      : [];
  }),
);
const heldGroups = computed(() =>
  [
    {
      label: c.paused,
      disabled: false,
      items: rows.value.filter(({ schedule }) => schedule.paused),
    },
    {
      label: c.unavailable,
      disabled: true,
      items: rows.value.filter(
        ({ schedule, disabled }) => !schedule.paused && disabled,
      ),
    },
  ].filter(({ items }) => items.length),
);
const exceptions = computed(() =>
  rows.value.flatMap(({ schedule }) => {
    return [false, true].flatMap((manual) => {
      const run = schedule.runs.find((run) => Boolean(run.manual) === manual);
      return run && isException(run)
        ? [{ title: schedule.title, id: `${schedule.id}/${manual}`, run }]
        : [];
    });
  }),
);
const dates = computed(() => {
  const days = new Map<string, PluginSchedule[]>();
  const upcoming = rows.value
    .filter(({ schedule, disabled }) => !schedule.paused && !disabled)
    .map(({ schedule }) => schedule)
    .sort((a, b) => a.next.localeCompare(b.next));
  for (const schedule of upcoming) {
    const day = schedule.next.slice(0, 10);
    const group = days.get(day) ?? [];
    group.push(schedule);
    days.set(day, group);
  }
  return Array.from(days, ([date, schedules]) => ({ date, schedules }));
});

function isException(
  run: ScheduledRun,
): run is ScheduledRun & { status: keyof typeof c.exceptions } {
  return (
    run.status === "skipped" ||
    run.status === "failed" ||
    run.status === "unknown"
  );
}
const reviewGroups = computed(() =>
  (["skipped", "failed", "unknown"] as const)
    .map((status) => ({
      label: c.exceptions[status],
      items: exceptions.value.filter(({ run }) => run.status === status),
    }))
    .filter(({ items }) => items.length),
);

const weekday = new Intl.DateTimeFormat("en-US", {
  weekday: "long",
  timeZone: "UTC",
});
function dayLabel(date: string) {
  if (date === activityToday) return c.today;
  if (date === activityTomorrow) return c.tomorrow;
  return weekday.format(new Date(date));
}
function toggle(id: string) {
  selected.value = selected.value === id ? "" : id;
}
async function togglePause(schedule: PluginSchedule) {
  selected.value = "";
  if (!schedule.paused) pausedOpen.value = true;
  emit("change", { ...schedule, paused: !schedule.paused });
  announcement.value = schedule.paused ? c.scheduleResumed : c.schedulePaused;
  await nextTick();
  document.getElementById(`${id}-${schedule.id}`)?.focus();
}
</script>

<template>
  <section class="activity-view" :aria-labelledby="`${id}-heading`">
    <div class="activity-content">
      <header class="activity-heading">
        <h1 :id="`${id}-heading`">{{ c.activity }}</h1>
        <img :src="deskCalendar" alt="" width="180" height="148" />
      </header>
      <div v-if="rows.length" class="agenda">
        <section :aria-labelledby="`${id}-upcoming`" class="agenda-dates">
          <h2 :id="`${id}-upcoming`" class="agenda-announcement">
            {{ c.upcoming }}
          </h2>
          <section
            v-for="{ date, schedules: daySchedules } in dates"
            :key="date"
            :aria-labelledby="`${id}-${date}`"
            class="agenda-day"
          >
            <h3
              :id="`${id}-${date}`"
              :aria-current="date === activityToday ? 'date' : undefined"
            >
              {{ dayLabel(date) }}
              <span>{{ formatActivityDate(date) }}</span>
            </h3>
            <ul>
              <ScheduleAgendaRow
                v-for="schedule in daySchedules"
                :id="`${id}-${schedule.id}`"
                :key="schedule.id"
                :schedule="schedule"
                :open="selected === schedule.id"
                @toggle="toggle(schedule.id)"
                @toggle-pause="togglePause(schedule)"
                @run-now="runNow(schedule)"
                @change="emit('change', $event)"
              />
            </ul>
          </section>
          <p v-if="!dates.length">{{ c.nothingUpcoming }}</p>
        </section>

        <div
          v-if="reviewGroups.length || heldGroups.length"
          class="agenda-review"
        >
          <SituateDisclosure
            v-for="group in reviewGroups"
            :key="group.label"
            class="agenda-disclosure"
          >
            <template #label>
              <span>{{ group.label }}</span>
              <small>{{ group.items.length }}</small>
            </template>
            <ul class="agenda-exceptions">
              <li v-for="item in group.items" :key="item.id">
                <small>
                  {{ formatActivityDate(item.run.at) }} ·
                  {{ formatActivityTime(item.run.at)
                  }}<template v-if="item.run.manual">
                    · {{ c.manual }}</template
                  >
                </small>
                <strong>{{ item.title }}</strong>
                <p>{{ exceptionLabel(item.run.status) }}</p>
              </li>
            </ul>
          </SituateDisclosure>
          <SituateDisclosure
            v-for="group in heldGroups"
            :key="group.label"
            :open="group.disabled ? undefined : pausedOpen"
            class="agenda-disclosure"
            @update:open="
              (open) => {
                if (!group.disabled) pausedOpen = open;
              }
            "
          >
            <template #label>
              <span>{{ group.label }}</span>
              <small>{{ group.items.length }}</small>
            </template>
            <ul>
              <ScheduleAgendaRow
                v-for="{ schedule, disabled } in group.items"
                :id="`${id}-${schedule.id}`"
                :key="schedule.id"
                :schedule="schedule"
                :open="selected === schedule.id"
                :disabled="disabled"
                unscheduled
                @toggle="toggle(schedule.id)"
                @toggle-pause="togglePause(schedule)"
                @run-now="runNow(schedule)"
                @change="emit('change', $event)"
              />
            </ul>
          </SituateDisclosure>
        </div>
        <span class="agenda-announcement" role="status">{{
          announcement
        }}</span>
      </div>
      <SituateEmptyState
        v-else
        class="agenda-empty"
        :title="c.empty"
        :description="c.emptyBody"
      />
    </div>
    <SituateDialog
      :open="!!startError"
      :aria-labelledby="`${id}-error-title`"
      :aria-describedby="`${id}-error-message`"
      @cancel.prevent="startError = ''"
    >
      <template #header>
        <h2 :id="`${id}-error-title`">{{ c.rejectedTitle }}</h2>
      </template>
      <p :id="`${id}-error-message`" role="alert">{{ startError }}</p>
      <template #actions>
        <SituateButton variant="secondary" autofocus @click="startError = ''">{{
          c.dismiss
        }}</SituateButton>
      </template>
    </SituateDialog>
  </section>
</template>

<style scoped>
.activity-view {
  --agenda-today-ink: var(--situate-accent-strong, var(--situate-violet-deep));
  --agenda-today-halo: var(--situate-accent-soft, var(--situate-lilac));
  --agenda-marker: 0.625rem;
  --agenda-marker-center: -0.6875rem;
  block-size: 100%;
  min-inline-size: 0;
  overflow: auto;
  overscroll-behavior: contain;
  container: activity-pane / inline-size;
  color: var(--situate-ink);
  background: var(--situate-surface);
}
/* Keep WebKit from counting the vertical scrollbar as horizontal range in RTL. */
.activity-view:dir(rtl) {
  direction: ltr;
}
.activity-view:dir(rtl) > .activity-content {
  direction: rtl;
}
.activity-content {
  box-sizing: content-box;
  margin-inline: auto;
  padding: var(--situate-space-8) 2.5rem var(--situate-space-12);
  max-inline-size: 44rem;
}
.activity-heading {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-4);
  margin-block-end: var(--situate-space-6);
}
.activity-heading h1 {
  margin: 0;
  min-inline-size: 0;
  font-family: var(--situate-font-display);
  font-size: 2.3125rem;
  font-weight: var(--situate-weight-display);
  letter-spacing: var(--situate-tracking-display);
  line-height: 1.15;
  overflow-wrap: anywhere;
}
.activity-heading img {
  box-sizing: border-box;
  display: block;
  flex: none;
  inline-size: clamp(3.75rem, 12cqi, 5rem);
  block-size: auto;
  padding: var(--situate-space-1) var(--situate-space-2);
  border-radius: var(--situate-radius-note);
  background: var(--situate-content-wash, var(--situate-note));
}
.agenda {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--situate-space-6);
}
.agenda-day {
  position: relative;
  --heading-midpoint: calc(var(--situate-text-lead) * 0.65);
}
.agenda-day + .agenda-day {
  margin-block-start: var(--situate-space-4);
}
.agenda-day:not(:last-of-type)::before,
.agenda-day h3::before {
  content: "";
  position: absolute;
  pointer-events: none;
}
.agenda-day:not(:last-of-type)::before {
  inset-block: var(--heading-midpoint)
    calc(-1 * (var(--situate-space-4) + var(--heading-midpoint)));
  inset-inline-start: var(--agenda-marker-center);
  border-inline-start: 1px solid var(--situate-line);
}
.agenda-day h3::before {
  box-sizing: border-box;
  inset-block-start: calc(var(--heading-midpoint) - var(--agenda-marker) / 2);
  inset-inline-start: calc(
    var(--agenda-marker-center) - (var(--agenda-marker) - 1px) / 2
  );
  inline-size: var(--agenda-marker);
  block-size: var(--agenda-marker);
  border: 1px solid var(--situate-control-line);
  border-radius: 50%;
  background: var(--situate-surface);
}
.agenda-day h3[aria-current="date"]::before {
  border-color: var(--agenda-today-ink);
  background: var(--agenda-today-ink);
  box-shadow: 0 0 0 var(--situate-space-1) var(--agenda-today-halo);
}
.agenda-day h3 {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 0 var(--situate-space-3);
  margin: 0;
  font-family: var(--situate-font-display);
  font-size: var(--situate-text-lead);
  font-weight: var(--situate-weight-display);
  line-height: 1.3;
  overflow-wrap: anywhere;
}
.agenda-day h3[aria-current="date"] {
  color: var(--agenda-today-ink);
}
.agenda-dates > p {
  margin: 0;
}
.agenda-day h3 span,
.agenda-review small {
  color: var(--situate-muted);
  font-family: var(--situate-font-body);
  font-size: var(--situate-text-caption);
  font-weight: var(--situate-weight-body);
  font-variant-numeric: tabular-nums;
}
.agenda-day h3 span {
  white-space: nowrap;
}
.agenda-day ul,
.agenda-review ul {
  margin: 0;
  padding: 0;
  list-style: none;
}
.agenda-review,
.agenda-exceptions li + li {
  border-block-start: 1px solid var(--situate-line);
}
.agenda-review {
  padding-block-start: var(--situate-space-2);
}
.agenda-disclosure :deep(> summary) {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
  overflow-wrap: anywhere;
}
.agenda-disclosure :deep(> summary) small {
  margin-inline-start: auto;
}
.agenda-disclosure :deep(> summary > .disclosure-chevron) {
  order: 1;
  flex: none;
  inline-size: 1rem;
  block-size: 1rem;
  margin: 0;
  color: var(--situate-muted);
}
.agenda-exceptions li {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-1);
  padding-block: var(--situate-space-2) var(--situate-space-3);
  font-size: var(--situate-text-small);
  overflow-wrap: anywhere;
}
.agenda-exceptions p {
  margin: 0;
}
.agenda-announcement {
  position: absolute;
  width: 1px;
  height: 1px;
  clip-path: inset(50%);
  overflow: hidden;
}
.agenda-empty {
  padding: 0;
}
@container activity-pane (max-width: 43.75rem) {
  .activity-content {
    padding-block-start: var(--situate-space-6);
    padding-inline: var(--situate-space-6);
  }
  .activity-heading h1 {
    font-size: var(--situate-text-title);
  }
}
@container activity-pane (max-width: 25rem) {
  .activity-content {
    padding-block-start: var(--situate-space-4);
    padding-inline: 1.25rem 1rem;
  }
}
@container activity-pane (max-width: 14rem) {
  .activity-heading img {
    display: none;
  }
}
</style>
