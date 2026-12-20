<script setup lang="ts">
import {
  computed,
  nextTick,
  onMounted,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import {
  SituateButton,
  SituateDialog,
  SituateIconButton,
  SituateRadio,
} from "../ui";
import { vOverflowTabStop } from "../ui/overflow-tab-stop";
import copy from "../localization/en.synchronization.json";
import SyncConflictComparison from "./SyncConflictComparison.vue";
import type {
  SyncConflict,
  SyncConflictChoice,
  SyncConflictSide,
} from "./conflicts";
import type { SyncStatus } from "./model";

const props = defineProps<{
  conflicts: SyncConflict[];
  status: SyncStatus;
  resolved: boolean;
  failed: boolean;
  active: boolean;
}>();
const emit = defineEmits<{
  resolve: [id: string, revision: number, choice: SyncConflictChoice];
  dismissError: [];
}>();
const heading = useTemplateRef<HTMLElement>("heading");
const title = useTemplateRef<HTMLElement>("title");
const textComparison =
  useTemplateRef<InstanceType<typeof SyncConflictComparison>>("textComparison");
const applyButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("applyButton");
const headingId = useId();
const reviewId = useId();
const errorId = useId();
const selectedId = ref<string>();
const choice = ref<SyncConflictChoice | "">("");
const changed = ref(false);
const wide = ref(false);
const sides: { id: SyncConflictSide; label: string; choiceLabel: string }[] = [
  {
    id: "local",
    label: copy.conflictThisDevice,
    choiceLabel: copy.conflictKeepLocal,
  },
  {
    id: "remote",
    label: copy.conflictOtherDevice,
    choiceLabel: copy.conflictKeepRemote,
  },
];
const review = computed(() =>
  props.active
    ? props.conflicts.find(({ id }) => id === selectedId.value)
    : undefined,
);
const textReview = computed(() => review.value?.kind === "text");
const allResolved = computed(() => props.resolved && !props.conflicts.length);
const summary = computed(() => {
  if (!allResolved.value)
    return props.conflicts.length ? copy.conflictsPaused : copy.noConflicts;
  if (props.status === "sending") return copy.conflictsResuming;
  if (props.status === "idle") return copy.conflictsUpToDate;
  return copy.indicator[props.status];
});

onMounted(() => {
  if (props.active) heading.value?.focus({ preventScroll: true });
});
watch(
  () => props.active,
  (active) => {
    if (!active) selectedId.value = undefined;
  },
);
watch(
  () => review.value?.revision,
  (revision, previous) => {
    if (
      revision !== undefined &&
      previous !== undefined &&
      previous !== revision
    ) {
      choice.value = "";
      changed.value = true;
    }
  },
);
watch(
  () => review.value?.id,
  async (id, previous) => {
    if (!id && previous && selectedId.value && props.active) {
      selectedId.value = undefined;
      await nextTick();
      heading.value?.focus({ preventScroll: true });
    }
  },
);
async function compare(id: string, event: MouseEvent) {
  (event.currentTarget as HTMLButtonElement).focus();
  choice.value = "";
  changed.value = false;
  wide.value = false;
  selectedId.value = id;
  await nextTick();
  title.value?.focus({ preventScroll: true });
}
async function toggleWide() {
  const restore = textComparison.value?.preservePosition();
  wide.value = !wide.value;
  await nextTick();
  restore?.();
}
function submit() {
  if (review.value && choice.value)
    emit("resolve", review.value.id, review.value.revision, choice.value);
}
async function dismissError() {
  emit("dismissError");
  await nextTick();
  applyButton.value?.focus({ preventScroll: true });
}
</script>

<template>
  <section class="sync-conflicts" :aria-labelledby="headingId">
    <h3 :id="headingId" ref="heading" tabindex="-1">
      {{ allResolved ? copy.conflictsResolved : copy.conflictsTitle }}
    </h3>
    <p class="sync-conflict-summary" role="status">{{ summary }}</p>
    <ul v-if="conflicts.length" class="sync-conflict-list">
      <li
        v-for="item in conflicts"
        :key="item.id"
        class="setting-row sync-conflict-row"
      >
        <div>
          <strong>{{ item.name }}</strong>
          <p>{{ copy.conflictKind[item.kind] }} · {{ item.context }}</p>
        </div>
        <SituateButton
          size="small"
          variant="secondary"
          :aria-label="copy.compareConflict.replace('{name}', item.name)"
          @click="compare(item.id, $event)"
          >{{ copy.compareVersions }}</SituateButton
        >
      </li>
    </ul>
  </section>

  <SituateDialog
    v-if="review"
    open
    class="sync-conflict-dialog"
    :class="{ 'text-review': textReview, 'wide-review': wide }"
    :aria-labelledby="reviewId"
    @cancel.prevent="selectedId = undefined"
  >
    <template #header>
      <h2 :id="reviewId" ref="title" tabindex="-1">
        {{ review.name }}
      </h2>
      <SituateIconButton
        v-if="textReview"
        :icon="wide ? 'restore' : 'expand'"
        :label="wide ? copy.conflictRestoreView : copy.conflictExpandView"
        @click="toggleWide"
      />
    </template>
    <div
      v-overflow-tab-stop
      class="sync-conflict-body"
      :role="textReview ? undefined : 'region'"
      :aria-label="textReview ? undefined : copy.compareVersions"
    >
      <p v-if="!textReview" data-dialog-help>{{ review.context }}</p>
      <p v-if="changed" role="status">{{ copy.conflictIncomingChanged }}</p>
      <form :id="`${reviewId}-form`" @submit.prevent="submit">
        <fieldset class="sync-conflict-choices">
          <legend :class="{ 'sr-only': textReview }">
            {{ copy.conflictChooseVersion }}
          </legend>
          <SyncConflictComparison
            v-if="textReview"
            :key="review.revision"
            ref="textComparison"
            v-model="choice"
            :conflict="review"
            :group="`${reviewId}-choice`"
          />
          <div v-else class="sync-conflict-versions">
            <section
              v-for="side in sides"
              :key="side.id"
              class="sync-conflict-version"
              :class="{ 'is-selected': choice === side.id }"
              :aria-label="side.label"
              @click="choice = side.id"
            >
              <label
                :for="`${reviewId}-${side.id}`"
                class="sync-conflict-version-choice"
              >
                <SituateRadio
                  :id="`${reviewId}-${side.id}`"
                  v-model="choice"
                  :name="`${reviewId}-choice`"
                  :value="side.id"
                  :aria-label="side.choiceLabel"
                  required
                />
                <strong>{{ side.label }}</strong>
              </label>
              <span>{{ review.versions[side.id][0] }}</span>
            </section>
          </div>
          <label
            v-if="review.kind === 'binary'"
            :for="`${reviewId}-both`"
            class="sync-conflict-both-choice"
          >
            <SituateRadio
              :id="`${reviewId}-both`"
              v-model="choice"
              :name="`${reviewId}-choice`"
              value="both"
              required
            />
            {{ copy.conflictKeepBoth }}
          </label>
        </fieldset>
      </form>
      <p
        v-if="review.kind === 'binary' && review.separateCopy"
        data-dialog-help
      >
        {{ copy.conflictBinaryDetails.replace("{name}", review.separateCopy) }}
      </p>
      <p v-else-if="review.kind === 'plugin'" data-dialog-help>
        {{ copy.conflictPluginDetails }}
      </p>
    </div>
    <template #actions>
      <SituateButton
        variant="secondary"
        size="small"
        @click="selectedId = undefined"
        >{{ copy.conflictLater }}</SituateButton
      >
      <SituateButton
        ref="applyButton"
        size="small"
        type="submit"
        :form="`${reviewId}-form`"
        :disabled="!choice"
        >{{ copy.conflictApply }}</SituateButton
      >
    </template>
  </SituateDialog>
  <SituateDialog
    v-if="review && failed"
    open
    :aria-labelledby="errorId"
    :aria-describedby="`${errorId}-body`"
    @cancel.prevent="dismissError"
  >
    <template #header
      ><h2 :id="errorId">{{ copy.conflictApplyFailedTitle }}</h2></template
    >
    <p :id="`${errorId}-body`">{{ copy.conflictApplyFailedBody }}</p>
    <template #actions>
      <SituateButton size="small" autofocus @click="dismissError">{{
        copy.conflictDismissError
      }}</SituateButton>
    </template>
  </SituateDialog>
</template>

<style scoped>
.sync-conflicts h3:focus,
.sync-conflict-dialog h2:focus {
  outline: none;
}
.sync-conflict-summary {
  max-inline-size: 55ch;
  margin-block: var(--situate-space-2) var(--situate-space-4);
}
.sync-conflict-list {
  padding: 0;
  margin: 0;
  list-style: none;
}
.sync-conflict-row {
  flex-wrap: wrap;
  overflow-wrap: anywhere;
}
.sync-conflict-dialog.situate-dialog {
  inline-size: min(720px, calc(100% - var(--situate-space-8)));
}
.sync-conflict-dialog[open] {
  display: grid;
  grid-template-rows: auto minmax(0, 1fr) auto;
  overflow: hidden;
}
.sync-conflict-body {
  min-block-size: 0;
  overflow: auto;
  overscroll-behavior: contain;
}
.text-review .sync-conflict-body {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding: 2px;
}
.text-review form,
.text-review fieldset {
  display: flex;
  flex-direction: column;
  min-block-size: 0;
}
.wide-review.situate-dialog {
  inline-size: min(1120px, calc(100% - var(--situate-space-4)));
  block-size: min(
    960px,
    calc(var(--app-viewport-height, 100dvh) - var(--situate-space-4))
  );
  max-block-size: none;
}
.text-review:not(.wide-review) :deep(.comparison-scroll) {
  max-block-size: 19rem;
}
.wide-review form,
.wide-review fieldset,
.wide-review :deep(.comparison),
.wide-review :deep(.comparison-scroll) {
  flex: 1;
}
.sync-conflict-versions {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
  gap: var(--situate-space-3);
}
.sync-conflict-version {
  min-inline-size: 0;
  padding: 0 var(--situate-space-3) var(--situate-space-3);
  cursor: pointer;
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
}
.sync-conflict-version.is-selected {
  border-color: var(--situate-accent-strong, var(--situate-violet-deep));
  box-shadow: inset 0 0 0 var(--situate-stroke-divider)
    var(--situate-accent-strong, var(--situate-violet-deep));
}
.sync-conflict-version strong {
  font-size: var(--situate-text-small);
}
.sync-conflict-choices {
  min-inline-size: 0;
  border: 0;
  padding: 0;
  margin: 0;
}
.sync-conflict-version-choice,
.sync-conflict-both-choice {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
  cursor: pointer;
}
.sync-conflict-choices input {
  flex: none;
  margin: 0;
}
.sync-conflict-both-choice {
  margin-block-start: var(--situate-space-2);
}
@media (forced-colors: active) {
  .sync-conflict-version.is-selected {
    border-color: Highlight;
  }
}
</style>
