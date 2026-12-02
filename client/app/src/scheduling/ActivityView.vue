<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  ref,
  shallowRef,
  useId,
  watch,
} from "vue";
import { localizeError, t } from "@situate/localization";
import { listen } from "@tauri-apps/api/event";
import {
  SituateButton,
  SituateDisclosure,
  SituateEmptyState,
  SituateLoading,
} from "@situate/ui";
import deskCalendar from "../../../../design/brand/assets/desk-calendar.svg";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SituateErrorScreen from "../components/SituateErrorScreen.vue";
import type { ViewTarget } from "../layout/navigation";
import AgendaRow from "./AgendaRow.vue";
import {
  dateKey,
  dateLabel,
  runKey,
  scheduleEvents,
  scheduleKey,
  scheduleSnapshot,
  startScheduleRun,
  statusLabel,
  timeLabel,
  weekdayLabel,
  type Change,
  type ScheduleRow,
  type ScheduleRun,
} from "./model";

const props = defineProps<{ workspaceId: string }>();
const emit = defineEmits<{ navigate: [ViewTarget]; leave: [] }>();
const id = useId();
const scope = shallowRef<Awaited<ReturnType<typeof scheduleSnapshot>>>();
const selected = ref("");
const pausedOpen = ref(false);
const failure = ref<unknown>();
const loading = computed(() => !scope.value && !failure.value);
const actionError = ref<unknown>();
let focusAfterError: string | undefined;
const incompleteListNotice = ref(false);
const busy = ref(false);
const starting = ref("");
const root = ref<HTMLElement>();
const heading = ref<HTMLElement>();
const now = ref(Date.now());
const today = computed(() => dateKey(now.value));
let serial = 0;
let disposed = false;
const timer = setInterval(() => {
  now.value = Date.now();
}, 10_000);
let refreshAfterAction = false;
const listener = listen<string>(scheduleEvents, ({ payload }) => {
  if (payload !== props.workspaceId) return;
  if (busy.value) refreshAfterAction = true;
  else void load();
});
onBeforeUnmount(() => {
  disposed = true;
  clearInterval(timer);
  void listener.then((close) => close()).catch(() => {});
});
watch(
  () => props.workspaceId,
  async () => {
    const request = ++serial;
    scope.value = undefined;
    selected.value = "";
    failure.value = undefined;
    incompleteListNotice.value = false;
    actionError.value = undefined;
    focusAfterError = undefined;
    // Listen first so a schedule change cannot fall between the read and subscription.
    await listener.catch(() => {});
    if (!disposed && request === serial) void load();
  },
  { immediate: true },
);

function acceptSnapshot(snapshot: NonNullable<typeof scope.value>) {
  if (snapshot.storageUnavailable && !scope.value?.storageUnavailable) {
    incompleteListNotice.value = true;
  } else if (!snapshot.storageUnavailable) {
    incompleteListNotice.value = false;
  }
  scope.value = snapshot;
}

function scheduleElement(key: string) {
  return [
    ...(root.value?.querySelectorAll<HTMLElement>("[data-schedule-key]") ?? []),
  ].find((item) => item.dataset.scheduleKey === key);
}

function focusedRunKey() {
  const focused = document.activeElement;
  if (
    focused instanceof HTMLElement &&
    root.value?.contains(focused) &&
    focused.matches(".activity-run")
  ) {
    return focused.closest<HTMLElement>("[data-schedule-key]")?.dataset
      .scheduleKey;
  }
}

function restoreRunFocus(key: string) {
  if (disposed || document.activeElement !== document.body) return;
  const row = scheduleElement(key);
  for (const selector of [".activity-run", ".activity-trigger"]) {
    const control = row?.querySelector<HTMLElement>(selector);
    if (!control) continue;
    control.focus();
    if (document.activeElement === control) return;
  }
  heading.value?.focus();
}

async function dismissError() {
  if (actionError.value) actionError.value = undefined;
  else incompleteListNotice.value = false;
  if (incompleteListNotice.value || !focusAfterError) return;
  const key = focusAfterError;
  focusAfterError = undefined;
  await nextTick();
  restoreRunFocus(key);
}

async function load() {
  const request = ++serial;
  try {
    const snapshot = await scheduleSnapshot(props.workspaceId);
    if (!disposed && request === serial) {
      const key = focusedRunKey();
      acceptSnapshot(snapshot);
      failure.value = undefined;
      if (key) {
        await nextTick();
        if (request === serial) restoreRunFocus(key);
      }
    }
  } catch (error) {
    if (!disposed && request === serial) failure.value = error;
  }
}
async function change(update: Change, complete: (ok: boolean) => void) {
  if (busy.value) return;
  busy.value = true;
  const request = ++serial;
  try {
    const snapshot = await scheduleSnapshot(props.workspaceId, update);
    if (disposed || request !== serial) return;
    acceptSnapshot(snapshot);
    if (update.operation === "pause") {
      const key = `${update.plugin}/${update.schedule}`;
      selected.value = "";
      if (update.paused) pausedOpen.value = true;
      await nextTick();
      scheduleElement(key)?.querySelector("button")?.focus();
    }
    complete(true);
  } catch (error) {
    if (!disposed && request === serial) {
      actionError.value = error;
      complete(false);
    }
  } finally {
    finishAction();
  }
}
function finishAction() {
  busy.value = false;
  if (refreshAfterAction && !disposed) {
    refreshAfterAction = false;
    void load();
  }
}
async function runNow(row: ScheduleRow) {
  if (busy.value) return;
  busy.value = true;
  starting.value = scheduleKey(row);
  const request = ++serial;
  try {
    await startScheduleRun(props.workspaceId, row);
    if (!disposed && request === serial) {
      refreshAfterAction = false;
      await load();
    }
  } catch (error) {
    if (!disposed && request === serial) {
      const key = focusedRunKey();
      if (key === starting.value) focusAfterError = key;
      actionError.value = error;
      if (error === "native.scheduling.changed") refreshAfterAction = true;
    }
  } finally {
    starting.value = "";
    finishAction();
  }
}
function toggle(row: ScheduleRow) {
  const key = scheduleKey(row);
  selected.value = selected.value === key ? "" : key;
}
const byDate = computed(() => {
  const days = new Map<string, { instant: number; schedules: ScheduleRow[] }>();
  const upcoming = (scope.value?.schedules ?? [])
    .filter((row) => row.next !== null)
    .sort((a, b) => a.next! - b.next!);
  for (const row of upcoming) {
    const instant = row.next!;
    const key = dateKey(instant);
    const group = days.get(key) ?? { instant, schedules: [] };
    group.schedules.push(row);
    days.set(key, group);
  }
  return Array.from(days.entries());
});
const held = computed(() => {
  const groups = {
    paused: [] as ScheduleRow[],
    unavailable: [] as ScheduleRow[],
    unassigned: [] as ScheduleRow[],
    running: [] as ScheduleRow[],
    ended: [] as ScheduleRow[],
  };
  for (const row of scope.value?.schedules ?? []) {
    if (row.next !== null) continue;
    const status = row.paused
      ? "paused"
      : row.unavailable
        ? "unavailable"
        : !row.devices.length
          ? "unassigned"
          : row.runs.some((run) => run.status === "running")
            ? "running"
            : "ended";
    groups[status].push(row);
  }
  return groups;
});
type Exception = { row: ScheduleRow; run: ScheduleRun };
const exceptions = computed(() => {
  const groups = {
    skipped: [] as Exception[],
    failed: [] as Exception[],
    unknown: [] as Exception[],
  };
  for (const row of scope.value?.schedules ?? []) {
    for (const manual of [false, true]) {
      const run = (row.latestRuns ?? row.runs).find(
        (run) => Boolean(run.manual) === manual,
      );
      if (
        run &&
        (run.status === "skipped" ||
          run.status === "failed" ||
          run.status === "unknown")
      )
        groups[run.status].push({ row, run });
    }
  }
  return groups;
});
function dayLabel(instant: number, key: string) {
  if (key === today.value) return t("scheduling.today");
  const tomorrow = new Date(now.value);
  tomorrow.setDate(tomorrow.getDate() + 1);
  if (key === dateKey(+tomorrow)) return t("scheduling.tomorrow");
  return weekdayLabel(instant);
}
function openConversation(conversationId: string) {
  emit("navigate", { kind: "conversation", conversationId });
}
</script>

<template>
  <section ref="root" class="activity-view" :aria-labelledby="`${id}-title`">
    <div class="activity-content">
      <header class="activity-heading">
        <h1 :id="`${id}-title`" ref="heading" tabindex="-1">
          {{ t("scheduling.title") }}
        </h1>
        <img
          v-if="!failure"
          :src="deskCalendar"
          alt=""
          width="180"
          height="148"
        />
      </header>
      <SituateLoading
        v-if="loading"
        pending
        placement="inline"
        :label="t('scheduling.loading')"
      />
      <div :aria-busy="loading">
        <SituateErrorScreen
          v-if="failure"
          :title="t('layoutHost.viewUnavailable')"
          :message="localizeError(failure)"
        >
          <template #actions>
            <SituateButton size="small" @click="load">{{
              t("layoutHost.retry")
            }}</SituateButton>
            <SituateButton
              variant="ghost"
              size="small"
              @click="emit('leave')"
              >{{ t("layoutHost.chooseView") }}</SituateButton
            >
          </template>
        </SituateErrorScreen>
        <SituateEmptyState
          v-else-if="scope && !scope.schedules.length"
          :title="t('scheduling.empty')"
          :description="t('scheduling.emptyHelp')"
          class="activity-empty"
        />
        <div v-else-if="scope" class="activity-agenda">
          <section :aria-labelledby="`${id}-upcoming`" class="activity-dates">
            <h2 :id="`${id}-upcoming`" class="activity-visually-hidden">
              {{ t("scheduling.upcoming") }}
            </h2>
            <section
              v-for="[key, day] in byDate"
              :key="key"
              class="activity-day"
              :aria-labelledby="`${id}-${key}`"
            >
              <h3
                :id="`${id}-${key}`"
                :aria-current="key === today ? 'date' : undefined"
              >
                {{ dayLabel(day.instant, key) }}
                <span>{{ dateLabel(day.instant) }}</span>
              </h3>
              <ul>
                <AgendaRow
                  v-for="row in day.schedules"
                  :key="scheduleKey(row)"
                  :data-schedule-key="scheduleKey(row)"
                  :workspace-id="workspaceId"
                  :row="row"
                  :devices="scope.devices"
                  :current-device="scope.currentDevice"
                  :open="selected === scheduleKey(row)"
                  :busy="busy"
                  :starting="starting === scheduleKey(row)"
                  @toggle="toggle(row)"
                  @change="change"
                  @run-now="runNow(row)"
                  @conversation="openConversation"
                  @error="actionError = $event"
                />
              </ul>
            </section>
            <p v-if="!byDate.length">{{ t("scheduling.noUpcoming") }}</p>
          </section>
          <div
            v-if="
              Object.values(held).some((items) => items.length) ||
              Object.values(exceptions).some((items) => items.length)
            "
            class="activity-review"
          >
            <template v-for="(items, status) in exceptions" :key="status">
              <SituateDisclosure
                v-if="items.length"
                class="activity-disclosure"
              >
                <template #label>
                  <span>{{ statusLabel(status) }}</span>
                  <small>{{ items.length }}</small>
                </template>
                <ul>
                  <li
                    v-for="{ row, run } in items"
                    :key="`${scheduleKey(row)}/${runKey(run)}`"
                    class="activity-exception"
                  >
                    <small
                      >{{ dateLabel(run.due) }} · {{ timeLabel(run.due)
                      }}<template v-if="run.manual">
                        · {{ t("scheduling.manualRun") }}</template
                      ></small
                    >
                    <strong data-localization-content="user">{{
                      row.title
                    }}</strong>
                    <p>
                      {{
                        t(
                          status === "skipped"
                            ? "scheduling.reasonSkipped"
                            : status === "failed"
                              ? "scheduling.reasonFailed"
                              : "scheduling.reasonUnknown",
                        )
                      }}
                    </p>
                    <SituateButton
                      v-if="run.conversation"
                      size="small"
                      variant="ghost"
                      @click="openConversation(run.conversation)"
                      >{{ t("scheduling.openConversation") }}</SituateButton
                    >
                  </li>
                </ul>
              </SituateDisclosure>
            </template>
            <template v-for="(items, status) in held" :key="status">
              <SituateDisclosure
                v-if="items.length"
                :open="status === 'paused' ? pausedOpen : undefined"
                class="activity-disclosure"
                @update:open="
                  (value) => {
                    if (status === 'paused') pausedOpen = value;
                  }
                "
              >
                <template #label>
                  <span>{{ statusLabel(status) }}</span>
                  <small>{{ items.length }}</small>
                </template>
                <ul>
                  <AgendaRow
                    v-for="row in items"
                    :key="scheduleKey(row)"
                    :data-schedule-key="scheduleKey(row)"
                    :workspace-id="workspaceId"
                    :row="row"
                    :devices="scope.devices"
                    :current-device="scope.currentDevice"
                    :open="selected === scheduleKey(row)"
                    :busy="busy"
                    :starting="starting === scheduleKey(row)"
                    held
                    @toggle="toggle(row)"
                    @change="change"
                    @run-now="runNow(row)"
                    @conversation="openConversation"
                    @error="actionError = $event"
                  />
                </ul>
              </SituateDisclosure>
            </template>
          </div>
        </div>
      </div>
    </div>
    <ErrorDialog
      :open="!!actionError || incompleteListNotice"
      :title="actionError ? undefined : t('scheduling.incompleteList')"
      :message="
        actionError
          ? localizeError(actionError)
          : t('scheduling.incompleteListHelp')
      "
      @dismiss="dismissError"
    />
  </section>
</template>

<style scoped>
.activity-view {
  --activity-today-ink: var(
    --situate-accent-strong,
    var(--situate-violet-deep)
  );
  --activity-today-halo: var(--situate-accent-soft, var(--situate-lilac));
  --activity-marker: 0.625rem;
  --activity-marker-center: -0.6875rem;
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
  max-inline-size: 44rem;
  margin-inline: auto;
  padding: var(--situate-space-8) 2.5rem var(--situate-space-12);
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
.activity-agenda {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--situate-space-6);
}
.activity-visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  clip-path: inset(50%);
  overflow: hidden;
}
.activity-day {
  position: relative;
  --heading-midpoint: calc(var(--situate-text-lead) * 0.65);
}
.activity-day + .activity-day {
  margin-block-start: var(--situate-space-4);
}
.activity-day:not(:last-of-type)::before,
.activity-day h3::before {
  content: "";
  position: absolute;
  pointer-events: none;
}
.activity-day:not(:last-of-type)::before {
  inset-block: var(--heading-midpoint)
    calc(-1 * (var(--situate-space-4) + var(--heading-midpoint)));
  inset-inline-start: var(--activity-marker-center);
  border-inline-start: 1px solid var(--situate-line);
}
.activity-day h3::before {
  box-sizing: border-box;
  inset-block-start: calc(var(--heading-midpoint) - var(--activity-marker) / 2);
  inset-inline-start: calc(
    var(--activity-marker-center) - (var(--activity-marker) - 1px) / 2
  );
  inline-size: var(--activity-marker);
  block-size: var(--activity-marker);
  border: 1px solid var(--situate-control-line);
  border-radius: 50%;
  background: var(--situate-surface);
}
.activity-day h3[aria-current="date"]::before {
  border-color: var(--activity-today-ink);
  background: var(--activity-today-ink);
  box-shadow: 0 0 0 var(--situate-space-1) var(--activity-today-halo);
}
.activity-day h3 {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 0 var(--situate-space-3);
  margin: 0;
  font-family: var(--situate-font-display);
  font-size: var(--situate-text-lead);
  font-weight: var(--situate-weight-display);
  line-height: 1.3;
  overflow-wrap: anywhere;
}
.activity-day h3[aria-current="date"] {
  color: var(--activity-today-ink);
}
.activity-dates > p {
  margin: 0;
}
.activity-day h3 span,
.activity-review small {
  color: var(--situate-muted);
  font-family: var(--situate-font-body);
  font-size: var(--situate-text-caption);
  font-weight: var(--situate-weight-body);
  font-variant-numeric: tabular-nums;
}
.activity-day h3 span {
  white-space: nowrap;
}
.activity-day ul,
.activity-review ul {
  padding: 0;
  margin: 0;
  list-style: none;
}
.activity-review,
.activity-exception + .activity-exception {
  border-block-start: 1px solid var(--situate-line);
}
.activity-review {
  padding-block-start: var(--situate-space-2);
}
.activity-disclosure :deep(> summary) {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
  overflow-wrap: anywhere;
}
.activity-disclosure :deep(> summary small) {
  margin-inline-start: auto;
}
.activity-disclosure :deep(> summary > .disclosure-chevron) {
  order: 1;
  flex: none;
  inline-size: 1rem;
  block-size: 1rem;
  margin: 0;
  color: var(--situate-muted);
}
.activity-exception {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-1);
  padding-block: var(--situate-space-2) var(--situate-space-3);
  font-size: var(--situate-text-small);
  overflow-wrap: anywhere;
}
.activity-exception p {
  margin: 0;
}
.activity-empty {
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
