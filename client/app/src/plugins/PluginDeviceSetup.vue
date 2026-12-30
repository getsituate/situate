<script setup lang="ts">
import {
  computed,
  onBeforeUnmount,
  ref,
  shallowRef,
  useId,
  watchEffect,
  type DeepReadonly,
} from "vue";
import {
  SituateDialog,
  SituateButton,
  SituateCheckbox,
  SituateInput,
} from "@situate/ui";
import { t } from "@situate/localization";
import "@situate/localization/plugin-management";
import { recoveryMode } from "../recovery";
import { isPluginCopy, pluginDisplayName } from "./management";
import type { PluginRuntime, RuntimePlugin } from "./runtime";
import { canSetUp, needsReview, setupKey, setupPlan } from "./device-setup";

const props = defineProps<{
  plugins: Promise<PluginRuntime | undefined>;
  request?: { id?: string };
  linked?: boolean;
  develop: (assignment: string) => Promise<void>;
}>();
const emit = defineEmits<{ close: []; error: [error: unknown] }>();
const runtime = shallowRef<PluginRuntime>();
let current = true;
onBeforeUnmount(() => {
  current = false;
});
void props.plugins
  .then((owner) => {
    if (current) runtime.value = owner;
  })
  .catch((error) => {
    if (current) emit("error", error);
  });
const title = useId();
const help = useId();
const busy = ref(false);
const trusted = ref(false);
type Plugin = DeepReadonly<RuntimePlugin>;
const rows = shallowRef<readonly Plugin[]>([]);
const many = computed(() => rows.value.length > 6);
function unconfirmed(p: Plugin) {
  return p.activationPending && !p.offer?.suggested;
}
const query = ref("");
const selected = ref(new Set<string>());
const seen = new Set<string>();
const plan = computed(() =>
  setupPlan(runtime.value?.state.plugins ?? [], selected.value, "setup"),
);
const canEnableWithoutAI = computed(
  () =>
    plan.value.development.length > 0 &&
    !setupPlan(runtime.value?.state.plugins ?? [], selected.value, "enable")
      .development.length,
);
const shown = ref(false);
const ready = computed(
  () =>
    new Set(
      setupPlan(
        runtime.value?.state.plugins ?? [],
        new Set(
          rows.value
            .filter(
              (p) =>
                selected.value.has(p.id) ||
                (!unconfirmed(p) && !p.offer?.deferred),
            )
            .map((p) => p.id),
        ),
        "setup",
      ).packages.map((p) => p.pluginId),
    ),
);
const groups = computed(() => {
  const filter = query.value.trim().toLocaleLowerCase();
  const matches = rows.value.filter((p) =>
    pluginDisplayName(p).toLocaleLowerCase().includes(filter),
  );
  const ordinary = matches.filter((p) => !unconfirmed(p) && !p.offer?.deferred);
  function group(label: string, plugins: Plugin[], individual = false) {
    return {
      label: many.value
        ? t("pluginManagement.setupGroup", { label, count: plugins.length })
        : label,
      plugins,
      individual,
      allSelected: plugins.every((p) => selected.value.has(p.id)),
    };
  }
  return [
    group(
      t("pluginManagement.setupReview"),
      ordinary.filter((p) => !ready.value.has(p.id)),
    ),
    group(
      t("pluginManagement.setupReady"),
      ordinary.filter((p) => ready.value.has(p.id)),
    ),
    group(
      t("pluginManagement.setupDeferred"),
      matches.filter((p) => p.offer?.deferred && !unconfirmed(p)),
      true,
    ),
    group(
      t("pluginManagement.setupUnpublished"),
      matches.filter(unconfirmed),
      true,
    ),
  ].filter((g) => g.plugins.length);
});
function toggleGroup(plugins: readonly Plugin[], value: boolean) {
  for (const p of plugins) {
    if (value) selected.value.add(p.id);
    else selected.value.delete(p.id);
  }
}
let initial = true;
let manual: typeof props.request;
function close() {
  shown.value = false;
  rows.value = [];
  emit("close");
}

async function apply(
  mode: "automatic" | "setup" | "enable" | "later",
  ids: Set<string>,
) {
  const automatic = mode === "automatic";
  const later = mode === "later";
  const owner = runtime.value;
  if (!owner || busy.value || recoveryMode() !== false) return;
  const { packages, development } = setupPlan(
    owner.state.plugins,
    ids,
    later ? "setup" : mode,
  );
  const platform = owner.state.platform;
  busy.value = true;
  try {
    if (
      !automatic &&
      (selectionChanged(owner, ids) ||
        (mode === "enable" && development.length))
    ) {
      if (!trusted.value && owner.state.trusted)
        await owner.applySetup([], false, false);
      throw new Error("native.plugins.stateConflict");
    }
    const deferred = automatic
      ? []
      : rows.value.flatMap((p) =>
          !ids.has(p.id) && p.activationPending && p.offer && p.incarnation
            ? [
                {
                  pluginId: p.id,
                  incarnation: p.incarnation,
                  revision: p.offer.revision,
                },
              ]
            : [],
        );
    if (
      packages.length ||
      deferred.length ||
      (!automatic && !later && trusted.value !== owner.state.trusted)
    )
      await owner.applySetup(
        packages,
        automatic,
        automatic || later ? undefined : trusted.value,
        deferred,
      );
    if (!current || recoveryMode() !== false) return;
    if (!automatic && development.length) {
      const assignment = t("pluginManagement.setupAssignment", {
        platform,
        plugins: development.join(", "),
      });
      const candidates = owner.state.plugins.filter(
        (p) => development.includes(p.id) && p.blockedBy?.reason === "platform",
      );
      await props.develop(
        candidates.length
          ? assignment +
              "\n\n" +
              t("pluginManagement.verifyPlatform", {
                platform,
                plugins: candidates.map((p) => p.id).join(", "),
              })
          : assignment,
      );
    }
  } catch (error) {
    if (current) emit("error", error);
  } finally {
    if (current && !automatic) close();
    busy.value = false;
  }
}
watchEffect(() => {
  const state = runtime.value?.state;
  if (
    busy.value ||
    state?.status !== "ready" ||
    recoveryMode() !== false ||
    shown.value
  )
    return;
  const requested = props.request && props.request !== manual;
  const candidates = state.plugins.filter(
    (p) =>
      canSetUp(p) &&
      (requested
        ? !props.request?.id || props.request.id === p.id
        : p.activationPending &&
          p.offer &&
          !p.offer.deferred &&
          (!isPluginCopy(p.id) || p.offer.suggested) &&
          ((initial && (props.linked || !p.offer.draft)) ||
            p.offer.suggested) &&
          !seen.has(setupKey(p))),
  );
  if (!candidates.length) initial = false;
  if (!requested && !candidates.length) return;
  if (!requested && state.trusted) {
    const { packages } = setupPlan(
      state.plugins,
      new Set(candidates.map((p) => p.id)),
      "automatic",
    );
    if (packages.length) {
      const ids = new Set(packages.map((p) => p.pluginId));
      for (const plugin of candidates)
        if (ids.has(plugin.id)) seen.add(setupKey(plugin));
      void apply("automatic", ids);
      return;
    }
  }
  initial = false;
  manual = props.request;
  trusted.value = state.trusted;
  query.value = "";
  rows.value = candidates;
  selected.value = new Set(
    candidates
      .filter((p) =>
        props.request?.id
          ? p.id === props.request.id && !unconfirmed(p)
          : p.activationPending &&
            p.offer &&
            !unconfirmed(p) &&
            !p.offer.deferred,
      )
      .map((p) => p.id),
  );
  for (const p of candidates) seen.add(setupKey(p));
  shown.value = true;
});
function later() {
  if (!busy.value) void apply("later", new Set());
}
function selectionChanged(owner: PluginRuntime, ids: ReadonlySet<string>) {
  return rows.value.some(
    (p) =>
      ids.has(p.id) &&
      !owner.state.plugins.some(
        (next) =>
          setupKey(next) === setupKey(p) &&
          next.offer?.revision === p.offer?.revision &&
          next.revision === p.revision &&
          next.activationPending === p.activationPending &&
          next.offer?.draft === p.offer?.draft &&
          next.offer?.suggested === p.offer?.suggested &&
          next.error === p.error &&
          !next.requiredAppVersion,
      ),
  );
}
</script>

<template>
  <SituateDialog
    v-if="shown"
    class="device-setup"
    :class="{ 'many-plugins': many, 'with-review': rows.some(needsReview) }"
    :open="shown"
    :aria-labelledby="title"
    :aria-describedby="rows.length ? help : undefined"
    :aria-busy="busy"
    @cancel.prevent="later"
  >
    <template #header>
      <h2 :id="title" tabindex="-1" autofocus>
        {{ t("pluginManagement.setupTitle") }}
      </h2>
    </template>
    <template v-if="rows.length">
      <p :id="help" data-dialog-help>{{ t("pluginManagement.setupHelp") }}</p>
      <div v-if="many" class="setup-filter">
        <SituateInput
          type="search"
          v-model="query"
          :disabled="busy"
          :aria-label="t('pluginManagement.setupSearch')"
          :placeholder="t('pluginManagement.setupSearch')"
        />
        <span role="status" data-dialog-help>{{
          t("pluginManagement.setupSelected", { count: selected.size })
        }}</span>
      </div>
      <div class="setup-list" :key="query">
        <p v-if="!groups.length" role="status" data-dialog-help>
          {{ t("pluginManagement.setupEmpty") }}
        </p>
        <div
          v-for="group in groups"
          :key="group.label"
          role="group"
          :aria-label="group.label"
        >
          <div
            v-if="many || groups.length > 1 || group.individual"
            class="setup-group"
          >
            <span>{{ group.label }}</span>
            <SituateButton
              v-if="many && !group.individual && group.plugins.length > 1"
              variant="ghost"
              size="small"
              :disabled="busy"
              @click="toggleGroup(group.plugins, !group.allSelected)"
            >
              {{
                group.allSelected
                  ? t("pluginManagement.setupNone")
                  : t("pluginManagement.setupAll")
              }}
            </SituateButton>
          </div>
          <label
            v-for="plugin in group.plugins"
            :key="plugin.id"
            class="setup-choice"
          >
            <SituateCheckbox
              :model-value="selected.has(plugin.id)"
              :disabled="busy"
              @update:model-value="(value) => toggleGroup([plugin], value)"
            />
            <span data-localization-content="user">{{
              pluginDisplayName(plugin)
            }}</span>
          </label>
        </div>
      </div>
    </template>
    <label class="setup-choice setup-trust">
      <SituateCheckbox v-model="trusted" :disabled="busy" />
      <span>{{ t("pluginManagement.trustDevice") }}</span>
    </label>
    <p v-if="plan.development.length" data-dialog-help>
      {{ t("pluginManagement.setupChat") }}
    </p>
    <template #actions>
      <SituateButton variant="secondary" :disabled="busy" @click="later">{{
        rows.length
          ? t("pluginManagement.setupLater")
          : t("pluginManagement.cancel")
      }}</SituateButton>
      <SituateButton
        v-if="canEnableWithoutAI"
        variant="secondary"
        :disabled="busy"
        @click="apply('enable', selected)"
        >{{ t("pluginManagement.enableWithoutAI") }}</SituateButton
      >
      <SituateButton
        :disabled="
          busy || (!selected.size && trusted === runtime?.state.trusted)
        "
        @click="apply('setup', selected)"
        >{{
          plan.development.length
            ? t("pluginManagement.checkAndEnable")
            : selected.size
              ? t("pluginManagement.enable")
              : t("pluginManagement.setupApply")
        }}</SituateButton
      >
    </template>
  </SituateDialog>
</template>

<style scoped>
.device-setup[open] {
  display: flex;
  flex-direction: column;
}
.device-setup.many-plugins,
.device-setup.with-review {
  width: min(600px, calc(100% - 36px));
}
.device-setup :deep(.situate-dialog__header) {
  margin-bottom: var(--situate-space-2);
}
.device-setup :deep(.situate-dialog-actions) {
  margin-top: var(--situate-space-3);
}
.setup-filter,
.setup-group {
  display: flex;
  gap: var(--situate-space-3);
  justify-content: space-between;
  align-items: center;
}
.setup-filter {
  margin-bottom: var(--situate-space-3);
}
.setup-filter span {
  flex: none;
}
.setup-list {
  overflow: auto;
  overscroll-behavior: contain;
  max-height: 360px;
  min-height: var(--situate-target-min);
  border-block: var(--situate-stroke-divider) solid var(--situate-line);
}
.many-plugins .setup-list {
  height: 360px;
}
.setup-group {
  min-height: var(--situate-target-min);
  font-size: var(--situate-text-small);
  font-weight: 600;
  color: var(--situate-muted);
}
.setup-choice {
  display: flex;
  align-items: flex-start;
  gap: var(--situate-space-3);
  min-height: var(--situate-target-min);
  padding: var(--situate-space-2-5) var(--situate-space-2);
  box-sizing: border-box;
  cursor: pointer;
  overflow-wrap: anywhere;
  border-radius: var(--situate-radius-small);
}
.setup-list .setup-choice:hover,
.setup-list .setup-choice:focus-within {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
.setup-choice input {
  flex: none;
  width: 20px;
  height: 20px;
  margin: var(--situate-space-0-5) 0 0;
}
.setup-trust {
  margin-top: var(--situate-space-1);
  font-size: var(--situate-text-small);
}
@media (max-width: 560px) {
  .device-setup[open].many-plugins {
    width: 100%;
    max-width: 100%;
    height: var(--app-viewport-height, 100dvh);
    max-height: 100dvh;
    padding: max(var(--situate-space-4), env(safe-area-inset-top))
      var(--situate-space-4)
      max(
        var(--situate-space-4),
        var(--app-safe-area-bottom, env(safe-area-inset-bottom))
      );
    border: 0;
    border-radius: 0;
  }
  .many-plugins .setup-list {
    flex: 1;
    height: auto;
    max-height: none;
  }
}
</style>
