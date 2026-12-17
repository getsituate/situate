<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowRef,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import { formatNumber, t } from "@situate/localization";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  SituateButton,
  SituateDialog,
  SituateDisclosure,
  SituateIconButton,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncConflictText from "./SyncConflictText.vue";
import {
  workspaceConflictComparison,
  workspaceConflictOffer,
  type ConflictComparison,
  type ConflictItem,
  type ConflictOffer,
  type SourceChoice,
} from "./conflict-review";

const props = defineProps<{
  scope: string;
  bindingId: string;
  checkId: number | null;
}>();
const emit = defineEmits<{ choose: [choice: SourceChoice] }>();
const heading = useId();
const title = useId();
const offer = shallowRef<ConflictOffer>();
const review = shallowRef<{
  item: ConflictItem;
  comparison: ConflictComparison;
}>();
const refresh = ref(0);
const loading = ref(false);
const failed = ref(false);
const wide = ref(false);
const comparison =
  useTemplateRef<InstanceType<typeof SyncConflictText>>("comparison");
let active = true;
let trigger: HTMLElement | null = null;
let unlisten: UnlistenFn | undefined;
onMounted(async () => {
  try {
    const dispose = await listen<{ scope: string }>(
      "sync-conflict-offer-changed",
      ({ payload }) => {
        if (payload.scope === props.scope) refresh.value++;
      },
    );
    if (!active) dispose();
    else unlisten = dispose;
  } catch {
    // The status check still refreshes the comparison offer.
  }
});
onBeforeUnmount(() => {
  active = false;
  unlisten?.();
});

watch(
  [() => props.scope, () => props.bindingId, () => props.checkId, refresh],
  async ([scope, binding], [previousScope, previousBinding], onCleanup) => {
    let current = true;
    onCleanup(() => {
      current = false;
    });
    if (scope !== previousScope || binding !== previousBinding) {
      offer.value = undefined;
      review.value = undefined;
      failed.value = false;
    }
    const reply = await workspaceConflictOffer(scope).catch(() => null);
    if (!current) return;
    const next = reply?.bindingId === binding ? reply : undefined;
    if (review.value && review.value.comparison.token !== next?.token) close();
    offer.value = next;
  },
  { immediate: true },
);

const sides = computed(
  () =>
    review.value && [
      { label: t("syncConflict.local"), value: review.value.comparison.local },
      {
        label: t("syncConflict.incoming"),
        value: review.value.comparison.incoming,
      },
    ],
);
const text = computed(() => {
  const pair = review.value?.comparison;
  if (pair?.local.kind === "text" && pair.incoming.kind === "text")
    return {
      local: pair.local.text,
      incoming: pair.incoming.text,
      localPath: pair.local.path,
      incomingPath: pair.incoming.path,
    };
  return undefined;
});
function kindLabel(kind: ConflictItem["kind"]) {
  switch (kind) {
    case "text":
      return t("syncConflict.text");
    case "binary":
      return t("syncConflict.binary");
    case "plugin":
      return t("syncConflict.plugin");
  }
}
async function compare(item: ConflictItem, event: MouseEvent) {
  const pending = offer.value;
  if (!pending || loading.value) return;
  const scope = props.scope;
  trigger = event.currentTarget as HTMLElement;
  loading.value = true;
  try {
    const reply = await workspaceConflictComparison(
      scope,
      pending.token,
      item.id,
    );
    if (
      !active ||
      props.scope !== scope ||
      props.bindingId !== pending.bindingId
    )
      return;
    if (
      reply.bindingId !== pending.bindingId ||
      reply.token !== pending.token ||
      reply.itemId !== item.id ||
      offer.value?.token !== pending.token
    )
      throw new Error();
    wide.value = false;
    review.value = { item, comparison: reply };
  } catch {
    if (
      active &&
      props.scope === scope &&
      props.bindingId === pending.bindingId
    )
      failed.value = true;
  } finally {
    loading.value = false;
  }
}
function choose(side: SourceChoice["side"]) {
  const match = review.value?.comparison;
  if (!match?.source || match.token !== offer.value?.token) return;
  close();
  emit("choose", { token: match.token, itemId: match.itemId, side });
}
async function toggleWide() {
  const restore = comparison.value?.preservePosition();
  wide.value = !wide.value;
  await nextTick();
  restore?.();
}
function restoreFocus() {
  void nextTick(() => trigger?.focus());
}
function close() {
  review.value = undefined;
  restoreFocus();
}
function fileSize(bytes: number) {
  const [size, unit] =
    bytes >= 1e6
      ? [bytes / 1e6, "MB"]
      : bytes >= 1e3
        ? [bytes / 1e3, "kB"]
        : [bytes, "B"];
  return t("syncConflict.fileSize", {
    size: formatNumber(Number(size), undefined, { maximumFractionDigits: 1 }),
    unit,
  });
}
function dismissError() {
  failed.value = false;
  restoreFocus();
}
</script>

<template>
  <div v-if="offer?.items.length" :aria-labelledby="heading" role="group">
    <h4 :id="heading">{{ t("syncConflict.title") }}</h4>
    <ul class="conflict-items">
      <li v-for="item in offer.items" :key="item.id">
        <div>
          <strong>{{ item.name }}</strong>
          <p>
            {{ kindLabel(item.kind)
            }}<template v-if="item.context"> · {{ item.context }}</template>
          </p>
        </div>
        <SituateButton
          size="small"
          variant="secondary"
          :disabled="loading"
          :aria-label="t('syncConflict.compareItem', { name: item.name })"
          @click="compare(item, $event)"
        >
          {{ t("syncConflict.compare") }}
        </SituateButton>
      </li>
    </ul>
  </div>
  <SituateDialog
    v-if="review"
    open
    class="conflict-dialog"
    :class="{ 'text-dialog': text, 'wide-dialog': wide }"
    :aria-labelledby="title"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="title" tabindex="-1" autofocus>{{ review.item.name }}</h2>
      <SituateIconButton
        v-if="text"
        :icon="wide ? 'restore' : 'expand'"
        :label="
          wide ? t('syncConflict.restoreView') : t('syncConflict.expandView')
        "
        @click="toggleWide"
      />
    </template>
    <template v-if="text">
      <p v-if="text.localPath !== text.incomingPath" data-dialog-help>
        {{
          t("syncConflict.pathComparison", {
            local: text.localPath,
            incoming: text.incomingPath,
          })
        }}
      </p>
      <p v-else data-dialog-help>{{ text.localPath }}</p>
      <SyncConflictText
        ref="comparison"
        :local="text.local"
        :incoming="text.incoming"
      />
    </template>
    <template v-else-if="review.comparison.source">
      <p data-dialog-help>{{ t("syncConflict.sourceHelp") }}</p>
      <p>
        {{
          t("syncConflict.changedSource", {
            count: review.comparison.source.changedCount,
          })
        }}
      </p>
      <ul>
        <li
          v-for="path in review.comparison.source.changedPaths"
          :key="path"
          data-localization-content="user"
        >
          {{ path }}
        </li>
      </ul>
    </template>
    <div v-if="!text" class="comparison-sides">
      <section v-for="side in sides" :key="side.label" :aria-label="side.label">
        <h3>{{ side.label }}</h3>
        <p v-if="'path' in side.value && side.value.path">
          {{ side.value.path }}
        </p>
        <template
          v-if="
            side.value.kind === 'binary' ||
            side.value.kind === 'previewUnavailable'
          "
        >
          <p data-localization-content="user">
            {{ fileSize(side.value.byteLength) }}
          </p>
          <p>{{ t("syncConflict.previewUnavailable") }}</p>
        </template>
        <p v-else-if="side.value.kind === 'plugin' && side.value.version">
          {{ t("syncConflict.pluginVersion", { version: side.value.version }) }}
        </p>
        <p v-else-if="side.value.kind === 'absent'">
          {{ t("syncConflict.absent") }}
        </p>
        <p v-else-if="side.value.kind === 'unproven'">
          {{ t("syncConflict.unproven") }}
        </p>
        <pre v-else-if="side.value.kind === 'text'" data-dialog-document>{{
          side.value.text
        }}</pre>
        <SituateDisclosure
          v-if="side.value.kind === 'binary' || side.value.kind === 'plugin'"
          :label="t('syncConflict.details')"
        >
          <p>
            {{
              t(
                side.value.kind === "binary"
                  ? "syncConflict.fileRevision"
                  : "syncConflict.pluginRevision",
                {
                  revision: side.value.revision,
                },
              )
            }}
          </p>
        </SituateDisclosure>
      </section>
    </div>
    <template #actions>
      <template v-if="review.comparison.source">
        <SituateButton variant="secondary" @click="choose('local')">{{
          t("syncConflict.useLocalSource")
        }}</SituateButton>
        <SituateButton variant="secondary" @click="choose('incoming')">{{
          t("syncConflict.useIncomingSource")
        }}</SituateButton>
      </template>
      <SituateButton variant="secondary" @click="close">{{
        t("workspace.close")
      }}</SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="failed"
    :message="t('syncConflict.compareFailed')"
    @dismiss="dismissError"
  />
</template>

<style scoped>
.conflict-items {
  list-style: none;
  margin: 0;
  padding: 0;
}
.conflict-items li {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-3);
  padding-block: var(--situate-space-2);
  border-block-end: var(--situate-stroke-divider) solid
    var(--situate-control-line);
  overflow-wrap: anywhere;
}
.conflict-items p {
  margin: 0;
  color: var(--situate-muted);
}
.text-dialog {
  width: min(58rem, calc(100% - 36px));
}
.wide-dialog {
  width: calc(100% - 36px);
}
.comparison-sides {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: var(--situate-space-3);
}
.comparison-sides section {
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
  padding: var(--situate-space-3);
}
.comparison-sides h3 {
  margin-block-start: 0;
}
.comparison-sides pre {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
