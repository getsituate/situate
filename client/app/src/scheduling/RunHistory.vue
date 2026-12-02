<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  ref,
  shallowRef,
  watch,
} from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDisclosure } from "@situate/ui";
import {
  dateLabel,
  loadScheduleHistory,
  runKey,
  statusLabel,
  timeLabel,
  type Device,
  type RunPage,
  type ScheduleRow,
  type ScheduleRun,
} from "./model";

const props = defineProps<{
  workspaceId: string;
  row: ScheduleRow;
  devices: Device[];
}>();
const emit = defineEmits<{ conversation: [string]; error: [unknown] }>();
const open = ref(false);
const loading = ref(false);
const list = ref<HTMLOListElement>();
const loaded = shallowRef<RunPage>();
const page = computed(() => loaded.value ?? props.row);
function mergeRuns(recent: ScheduleRun[], retained: ScheduleRun[]) {
  const keys = new Set(recent.map(runKey));
  return [...recent, ...retained.filter((run) => !keys.has(runKey(run)))];
}
watch(
  () => props.row.runs,
  (recent) => {
    if (loaded.value) {
      loaded.value = {
        ...loaded.value,
        runs: mergeRuns(recent, loaded.value.runs),
      };
    }
  },
);
let revision = 0;
function reset() {
  revision++;
  loading.value = false;
  loaded.value = undefined;
}
watch(
  open,
  (expanded) => {
    if (!expanded) reset();
  },
  { flush: "sync" },
);
watch(
  () => props.row.olderRuns?.incarnation,
  (incarnation, previous) => {
    if (previous && incarnation !== previous) reset();
  },
);
onBeforeUnmount(reset);

async function loadOlder() {
  const previousPage = page.value;
  if (loading.value || !previousPage.olderRuns) return;
  const expectedRevision = revision;
  const focused = document.activeElement;
  loading.value = true;
  try {
    const next = await loadScheduleHistory(
      props.workspaceId,
      props.row,
      previousPage.olderRuns,
    );
    if (expectedRevision !== revision) return;
    const retained = mergeRuns(page.value.runs, previousPage.runs);
    const retainedKeys = new Set(retained.map(runKey));
    const added = next.runs.filter((run) => !retainedKeys.has(runKey(run)));
    loaded.value = {
      runs: [...retained, ...added],
      olderRuns: next.olderRuns,
    };
    await nextTick();
    if (
      expectedRevision === revision &&
      (document.activeElement === focused ||
        document.activeElement === document.body)
    ) {
      const key = added[0] && runKey(added[0]);
      const index = key
        ? page.value.runs.findIndex((run) => runKey(run) === key)
        : -1;
      const firstAdded = index < 0 ? null : list.value?.children.item(index);
      if (firstAdded instanceof HTMLElement) firstAdded.focus();
    }
  } catch (error) {
    if (expectedRevision === revision) emit("error", error);
  } finally {
    if (expectedRevision === revision) loading.value = false;
  }
}
</script>

<template>
  <SituateDisclosure
    v-model:open="open"
    :label="t('scheduling.history')"
    class="activity-history"
  >
    <template v-if="open">
      <ol v-if="page.runs.length" ref="list">
        <li v-for="run in page.runs" :key="runKey(run)" tabindex="-1">
          <div class="activity-run-heading">
            <strong>{{ statusLabel(run.status) }}</strong>
            <div class="activity-run-when">
              {{ dateLabel(run.due, "numeric") }} · {{ timeLabel(run.due) }} ·
              <span data-localization-content="user">{{
                devices.find((device) => device.id === run.device)?.name
              }}</span
              ><template v-if="run.manual">
                · {{ t("scheduling.manualRun") }}</template
              >
            </div>
          </div>
          <SituateButton
            v-if="run.conversation"
            size="small"
            variant="ghost"
            @click="emit('conversation', run.conversation)"
            >{{ t("scheduling.openConversation") }}</SituateButton
          >
        </li>
      </ol>
      <p v-if="row.historyUnavailable">
        {{ t("scheduling.historyUnavailable") }}
      </p>
      <p v-else-if="!page.runs.length">{{ t("scheduling.neverRun") }}</p>
      <SituateButton
        v-if="page.olderRuns"
        :busy="loading"
        size="small"
        variant="secondary"
        @click="loadOlder"
        >{{ t("scheduling.loadOlder") }}</SituateButton
      >
    </template>
  </SituateDisclosure>
</template>

<style scoped>
.activity-history {
  border-block-start: 1px solid var(--situate-line);
}
.activity-history ol {
  padding: 0;
  list-style: none;
  margin: 0;
}
.activity-history li {
  padding-block: var(--situate-space-3);
  overflow-wrap: anywhere;
}
.activity-history li + li {
  border-block-start: 1px solid var(--situate-line);
}
.activity-run-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--situate-space-1) var(--situate-space-4);
}
.activity-run-when {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  font-variant-numeric: tabular-nums;
}
@container activity-row (max-width: 22rem) {
  .activity-run-heading {
    flex-direction: column;
    align-items: start;
  }
}
</style>
