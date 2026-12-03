<script setup lang="ts">
import {
  computed,
  defineAsyncComponent,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import {
  SituateButton,
  SituateIcon,
  SituateInfoButton,
  SituateLoading,
} from "@situate/ui";
import ShortcutSettings from "./ShortcutSettings.vue";
import SoundSettings from "../sounds/SoundSettings.vue";
import type { WorkspaceShortcuts } from "../layout/workspace-shortcuts";
import type { PresentationValue } from "../layout/navigation";
import {
  t,
  type Formats,
  type LocalizationSnapshot,
  type MessageKey,
  type Preferences,
} from "@situate/localization";
import { SituateSelect } from "@situate/ui";
import AppearanceSettings from "./AppearanceSettings.vue";
import { isIosProviderWorkspace } from "../workspaces/api";
import { supportsFirstDay } from "../onboarding/platform";
import WorkspaceContextSettings from "../onboarding/WorkspaceContextSettings.vue";
import {
  workspaceDocuments,
  type WorkspaceContextChat,
  type WorkspaceDocument,
} from "./workspace-context";
import ExperimentalSettings from "./ExperimentalSettings.vue";
import DictationSettings from "../dictation/DictationSettings.vue";
import { dictation } from "../dictation/runtime";
import { updates, updateReady } from "../updates/runtime";
import UpdateSettings from "../updates/UpdateSettings.vue";
import AboutSituate from "../updates/AboutSituate.vue";
import AnalyticsSettings from "../analytics/AnalyticsSettings.vue";
import ModelDiagnosticsSettings from "./ModelDiagnosticsSettings.vue";
import DiagnosticsSettings from "./DiagnosticsSettings.vue";
import {
  createIncidentHistory,
  type DiagnosticIncident,
  type IncidentHistory,
} from "../diagnostics/incidents";
import { analyticsPreference } from "../analytics/runtime";
import UpdateSymbol from "../updates/UpdateSymbol.vue";
import { useSyncPilot } from "../synchronization/pilot";
import { workspaceSyncReplacement } from "../synchronization/replacement";
import type { SetupSnapshot, SetupStatus } from "../synchronization/setup";
import type { Accent, AppearanceSnapshot } from "./accents";
import type { WorkspaceTheme } from "./theme-tokens";
import type { WorkspaceAiSettings } from "../ai/settings";
import type { PluginRuntime } from "../plugins/runtime";
import { guideTarget } from "../user-guide/guide";
import type { ViewTarget } from "../layout/navigation";
import "./settings.css";
const AiSettings = defineAsyncComponent(() => import("./AiSettings.vue"));
const SyncPairingApprover = defineAsyncComponent(
  () => import("../synchronization/SyncPairingApprover.vue"),
);
const SyncManagementSettings = defineAsyncComponent(
  () => import("../synchronization/SyncManagementSettings.vue"),
);
const SyncExchangeSettings = defineAsyncComponent(
  () => import("../synchronization/SyncExchangeSettings.vue"),
);
const SyncSetupSettings = defineAsyncComponent(
  () => import("../synchronization/SyncSetupSettings.vue"),
);
const SyncRecoveryKeySettings = defineAsyncComponent(
  () => import("../synchronization/SyncRecoveryKeySettings.vue"),
);
const SyncRestartSettings = defineAsyncComponent(
  () => import("../synchronization/SyncRestartSettings.vue"),
);
const props = defineProps<{
  mobile?: boolean;
  workspaceScope?: string;
  plugins?: Promise<PluginRuntime | undefined>;
  onMigrateGmail?: (assignment: string) => Promise<void>;
  onWorkspaceContextChat?: (request: WorkspaceContextChat) => Promise<void>;
  shortcuts?: WorkspaceShortcuts;
  workspaceName?: string;
  appearance?: AppearanceSnapshot | null;
  accent?: Accent;
  appearanceLoading?: boolean;
  appearanceSaving?: boolean;
  appearanceError?: MessageKey | "";
  themes?: readonly WorkspaceTheme[];
  selectedTheme?: string;
  themeBusy?: boolean;
  snapshot: LocalizationSnapshot | null;
  loading: boolean;
  saving: boolean;
  error: MessageKey | "";
  contentId?: string;
  presentation?: PresentationValue;
  incidentHistory?: IncidentHistory;
  incidentRequest?: DiagnosticIncident;
  sync?: SetupSnapshot | null;
}>();
const incidentHistory = props.incidentHistory ?? createIncidentHistory();
const emit = defineEmits<{
  change: [value: Preferences];
  accent: [value: Accent];
  theme: [key: string];
  retryAppearance: [];
  "ai-settings-saved": [settings: WorkspaceAiSettings];
  retry: [];
  connect: [];
  plugins: [];
  navigate: [target: ViewTarget];
  overview: [];
  presentation: [value: PresentationValue];
  incidentReviewed: [];
  syncStatus: [scope: string, status: SetupStatus];
}>();
const id = useId();
const providerWorkspace = computed(() =>
  isIosProviderWorkspace(props.workspaceScope),
);
const hasWorkspaceContext = computed(
  () =>
    !!props.workspaceScope &&
    (providerWorkspace.value ||
      supportsFirstDay(props.workspaceScope, props.mobile)),
);
const focusWorkspaceDocument = computed(() => {
  const value = props.presentation;
  if (!value || typeof value !== "object" || !("workspaceDocument" in value))
    return;
  return workspaceDocuments.find(
    (kind): kind is WorkspaceDocument => kind === value.workspaceDocument,
  );
});
const headings = computed(() => ({
  formats: t("settings.formats.title"),
  appearance: t("settings.appearance.title"),
  sounds: t("sounds.title"),
  context: t("firstSteps.contextTitle"),
  shortcuts: t("shortcuts.title"),
  sync: t("syncSetup.title"),
  ai: t("settings.ai.title"),
  dictation: t("dictation.title"),
  updates: t("updates.title"),
  analytics: t("settings.privacy.title"),
  incidents: t("diagnostics.title"),
  experimental: t("settings.experimental.title"),
  about: t("releaseHistory.about"),
}));
type SettingsPage = keyof typeof headings.value;
const legacyPage = computed(() => {
  const value = props.presentation;
  if (!value || typeof value !== "object" || !("page" in value)) return;
  return value.page === "diagnostics" && !props.mobile ? "ai" : value.page;
});
const selectedPage = computed(() => {
  const requested = props.contentId ?? legacyPage.value;
  const value = Object.keys(headings.value).find(
    (key): key is SettingsPage => key === requested,
  );
  if (
    !value ||
    (value === "context" && !hasWorkspaceContext.value) ||
    (value === "ai" && providerWorkspace.value) ||
    (value === "sync" && !syncAvailable.value) ||
    (value === "shortcuts" && (props.mobile || !props.shortcuts?.platform)) ||
    (value === "updates" && !updates.supported) ||
    (value === "dictation" && !dictation.supported) ||
    (value === "analytics" && analyticsPreference.value === null)
  )
    return;
  return value;
});
const page = computed(() => selectedPage.value ?? "formats");
const detail = computed(() => {
  if (!selectedPage.value) return false;
  if (props.contentId !== undefined) return true;
  const value = props.presentation;
  return (
    !!value &&
    typeof value === "object" &&
    "detail" in value &&
    value.detail === true
  );
});
const shortcutSearch = computed(() => {
  const value = props.presentation;
  return value &&
    typeof value === "object" &&
    "shortcutSearch" in value &&
    typeof value.shortcutSearch === "string"
    ? value.shortcutSearch.slice(0, 128)
    : "";
});
function updateShortcutSearch(search: string) {
  emit("presentation", {
    ...(props.contentId === undefined
      ? { page: "shortcuts", detail: detail.value }
      : {}),
    shortcutSearch: search.slice(0, 128),
  });
}
const aiVisited = ref(false);
const { enabled: syncEnabled } = useSyncPilot(
  () => !props.mobile && !!props.workspaceScope,
);
const replacementAvailable = ref(false);
const syncAvailable = computed(
  () => !!props.workspaceScope && (!!props.sync || replacementAvailable.value),
);
watch(
  [() => props.workspaceScope, syncEnabled],
  async ([scope, enabled], _, onCleanup) => {
    replacementAvailable.value = false;
    if (!scope || !enabled) return;
    let current = true;
    onCleanup(() => {
      current = false;
    });
    const reply = await workspaceSyncReplacement(scope, {
      action: "status",
    }).catch(() => null);
    if (current)
      replacementAvailable.value =
        reply?.kind === "ready" || reply?.kind === "pending";
  },
  { immediate: true },
);
watch([syncAvailable, syncEnabled], ([available, enabled]) => {
  if (!available && !enabled && page.value === "sync") void openPage("formats");
});
watch(
  [page, () => props.workspaceScope],
  ([value, scope], previous) => {
    if (scope !== previous?.[1] || value === "ai")
      aiVisited.value = value === "ai";
  },
  { immediate: true },
);
const title = useTemplateRef<HTMLElement>("title");
const categoryControl =
  useTemplateRef<InstanceType<typeof SituateButton>>("categoryControl");
const category = computed(() => categoryControl.value?.element);
const appearanceCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("appearanceCategoryControl");
const appearanceCategory = computed(
  () => appearanceCategoryControl.value?.element,
);
const soundCategoryControl = useTemplateRef<InstanceType<typeof SituateButton>>(
  "soundCategoryControl",
);
const soundCategory = computed(() => soundCategoryControl.value?.element);
const shortcutCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("shortcutCategoryControl");
const shortcutCategory = computed(() => shortcutCategoryControl.value?.element);
const aiCategoryControl =
  useTemplateRef<InstanceType<typeof SituateButton>>("aiCategoryControl");
const aiCategory = computed(() => aiCategoryControl.value?.element);
const dictationCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("dictationCategoryControl");
const dictationCategory = computed(
  () => dictationCategoryControl.value?.element,
);
const updatesCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("updatesCategoryControl");
const updatesCategory = computed(() => updatesCategoryControl.value?.element);
const analyticsCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("analyticsCategoryControl");
const analyticsCategory = computed(
  () => analyticsCategoryControl.value?.element,
);
const incidentCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("incidentCategoryControl");
const incidentCategory = computed(() => incidentCategoryControl.value?.element);
const experimentalCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("experimentalCategoryControl");
const experimentalCategory = computed(
  () => experimentalCategoryControl.value?.element,
);
const aboutCategoryControl = useTemplateRef<InstanceType<typeof SituateButton>>(
  "aboutCategoryControl",
);
const aboutCategory = computed(() => aboutCategoryControl.value?.element);
const syncCategoryControl = useTemplateRef<InstanceType<typeof SituateButton>>(
  "syncCategoryControl",
);
const syncCategory = computed(() => syncCategoryControl.value?.element);
const contextCategoryControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("contextCategoryControl");
const contextCategory = computed(() => contextCategoryControl.value?.element);
function openPage(value: SettingsPage) {
  if (detail.value && props.contentId === value) {
    title.value?.focus();
    return;
  }
  emit("navigate", { kind: "view", viewId: "settings", contentId: value });
}
let returnFocus: SettingsPage | undefined;
function back() {
  returnFocus = page.value;
  emit("overview");
}
watch(
  detail,
  (open) => {
    if (open || !returnFocus) return;
    const selected = {
      formats: category,
      appearance: appearanceCategory,
      sounds: soundCategory,
      context: contextCategory,
      sync: syncCategory,
      shortcuts: shortcutCategory,
      ai: aiCategory,
      dictation: dictationCategory,
      updates: updatesCategory,
      experimental: experimentalCategory,
      about: aboutCategory,
      analytics: analyticsCategory,
      incidents: incidentCategory,
    }[returnFocus];
    returnFocus = undefined;
    selected.value?.focus();
  },
  { flush: "post" },
);
const dates: { value: Formats["date"]; key: MessageKey }[] = [
  { value: "dmy-dot", key: "settings.formats.date.dmyDot" },
  { value: "dmy-slash", key: "settings.formats.date.dmySlash" },
  { value: "mdy", key: "settings.formats.date.mdy" },
  { value: "ymd", key: "settings.formats.date.ymd" },
];
const numbers: { value: Formats["number"]; key: MessageKey }[] = [
  { value: "dot-comma", key: "settings.formats.number.dotComma" },
  { value: "comma-dot", key: "settings.formats.number.commaDot" },
  { value: "dot-space", key: "settings.formats.number.dotSpace" },
  { value: "comma-space", key: "settings.formats.number.commaSpace" },
  { value: "dot-apostrophe", key: "settings.formats.number.dotApostrophe" },
];
function change(field: "language" | keyof Formats, event: Event): void {
  if (
    !props.snapshot ||
    props.loading ||
    props.saving ||
    !props.snapshot.writable
  )
    return;
  const control = event.target as HTMLSelectElement;
  const value = control.value;
  const preferences: Preferences = {
    language: props.snapshot.language,
    formats: { ...props.snapshot.formats },
  };
  if (field === "language")
    preferences.language = value as Preferences["language"];
  else Object.assign(preferences.formats, { [field]: value });
  control.value =
    field === "language"
      ? props.snapshot.language
      : props.snapshot.formats[field];
  emit("change", preferences);
}
</script>

<template>
  <section
    class="settings-view"
    :class="{ 'settings-detail-open': detail }"
    :aria-label="t('settings.title')"
  >
    <div class="settings-layout">
      <nav class="settings-categories" :aria-label="t('settings.categories')">
        <h1>{{ t("settings.title") }}</h1>
        <SituateButton
          variant="plain"
          ref="categoryControl"
          type="button"
          :aria-current="page === 'formats' ? 'page' : undefined"
          @click="openPage('formats')"
        >
          <span class="category-symbol" aria-hidden="true">{{
            t("settings.formats.symbol")
          }}</span
          ><span>{{ t("settings.formats.title") }}</span
          ><span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          variant="plain"
          ref="appearanceCategoryControl"
          type="button"
          :aria-current="page === 'appearance' ? 'page' : undefined"
          @click="openPage('appearance')"
        >
          <span class="category-symbol" aria-hidden="true">{{
            t("settings.appearance.symbol")
          }}</span>
          <span>{{ t("settings.appearance.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          variant="plain"
          ref="soundCategoryControl"
          type="button"
          :aria-current="page === 'sounds' ? 'page' : undefined"
          @click="openPage('sounds')"
        >
          <svg
            class="category-symbol"
            width="24"
            height="24"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path
              d="M3 9h4l5-4v14l-5-4H3zM16 9a5 5 0 0 1 0 6M19 6a9 9 0 0 1 0 12"
            />
          </svg>
          <span>{{ t("sounds.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="hasWorkspaceContext"
          ref="contextCategoryControl"
          variant="plain"
          type="button"
          :aria-current="page === 'context' ? 'page' : undefined"
          @click="openPage('context')"
        >
          <SituateIcon name="notes" class="category-symbol" />
          <span>{{ t("firstSteps.contextTitle") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="shortcuts?.platform && !mobile"
          ref="shortcutCategoryControl"
          variant="plain"
          :aria-current="page === 'shortcuts' ? 'page' : undefined"
          @click="openPage('shortcuts')"
        >
          <SituateIcon name="keyboard" class="category-symbol" />
          <span>{{ t("shortcuts.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="syncAvailable"
          variant="plain"
          ref="syncCategoryControl"
          type="button"
          :aria-current="page === 'sync' ? 'page' : undefined"
          @click="openPage('sync')"
        >
          <span class="category-symbol" aria-hidden="true">⇄</span>
          <span>{{ t("syncSetup.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="dictation.supported"
          variant="plain"
          ref="dictationCategoryControl"
          type="button"
          :aria-current="page === 'dictation' ? 'page' : undefined"
          @click="openPage('dictation')"
        >
          <SituateIcon name="mic" class="category-symbol" />
          <span>{{ t("dictation.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="!providerWorkspace"
          variant="plain"
          ref="aiCategoryControl"
          type="button"
          :aria-current="page === 'ai' ? 'page' : undefined"
          @click="openPage('ai')"
        >
          <span class="category-symbol" aria-hidden="true">{{
            t("settings.aiAccess.symbol")
          }}</span>
          <span>{{ t("settings.ai.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="updates.supported"
          variant="plain"
          ref="updatesCategoryControl"
          type="button"
          :aria-current="page === 'updates' ? 'page' : undefined"
          @click="openPage('updates')"
        >
          <UpdateSymbol class="category-symbol" />
          <span>{{ t("updates.title") }}</span>
          <span
            v-if="updateReady()"
            class="update-category-badge"
            role="img"
            :aria-label="t('updates.notice')"
          ></span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="workspaceScope"
          variant="plain"
          type="button"
          data-action="manage-plugins"
          @click="emit('plugins')"
        >
          <span class="category-symbol" aria-hidden="true">{{
            t("pluginManagement.symbol")
          }}</span>
          <span>{{ t("pluginManagement.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="analyticsPreference !== null"
          variant="plain"
          ref="analyticsCategoryControl"
          type="button"
          :aria-current="page === 'analytics' ? 'page' : undefined"
          @click="openPage('analytics')"
        >
          <SituateIcon name="shield" class="category-symbol" />
          <span>{{ t("settings.privacy.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          variant="plain"
          ref="incidentCategoryControl"
          type="button"
          :aria-current="page === 'incidents' ? 'page' : undefined"
          @click="openPage('incidents')"
        >
          <SituateIcon name="info" class="category-symbol" />
          <span>{{ t("diagnostics.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          variant="plain"
          ref="experimentalCategoryControl"
          type="button"
          :aria-current="page === 'experimental' ? 'page' : undefined"
          @click="openPage('experimental')"
        >
          <SituateIcon name="settings" class="category-symbol" />
          <span>{{ t("settings.experimental.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          variant="plain"
          ref="aboutCategoryControl"
          type="button"
          :aria-current="page === 'about' ? 'page' : undefined"
          @click="openPage('about')"
        >
          <SituateIcon name="info" class="category-symbol" />
          <span>{{ t("releaseHistory.about") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
        <SituateButton
          v-if="workspaceScope"
          variant="plain"
          @click="emit('navigate', guideTarget())"
        >
          <SituateIcon name="book-open" class="category-symbol" />
          <span>{{ t("userGuide.title") }}</span>
          <span class="category-arrow" aria-hidden="true">›</span>
        </SituateButton>
      </nav>
      <div class="settings-content">
        <div class="settings-content-inner">
          <SituateButton
            variant="plain"
            class="settings-back"
            type="button"
            @click="back"
          >
            {{ t("settings.back") }}
          </SituateButton>
          <header
            class="settings-page-heading"
            :class="{ 'shortcut-heading': page === 'shortcuts' }"
          >
            <h2 ref="title" tabindex="-1">{{ headings[page] }}</h2>
            <SituateInfoButton
              v-if="page === 'shortcuts'"
              :label="t('shortcuts.info')"
              :text="t('shortcuts.scope')"
            />
          </header>
          <ShortcutSettings
            v-if="page === 'shortcuts' && shortcuts?.platform"
            :shortcuts="shortcuts"
            :search="shortcutSearch"
            @update:search="updateShortcutSearch"
          />
          <AiSettings
            v-if="aiVisited"
            v-show="page === 'ai'"
            :key="workspaceScope"
            :workspace-scope="workspaceScope"
            @saved="emit('ai-settings-saved', $event)"
            @connect="emit('connect')"
          >
            <ModelDiagnosticsSettings v-if="page === 'ai' && !mobile" />
          </AiSettings>
          <DiagnosticsSettings
            v-if="page === 'incidents'"
            :history="incidentHistory"
            :requested="incidentRequest"
            :mobile="mobile"
            @reviewed="emit('incidentReviewed')"
          />
          <SyncExchangeSettings
            v-if="
              page === 'sync' &&
              workspaceScope &&
              sync?.exchange &&
              !sync.transfer
            "
            :key="workspaceScope"
            :scope="workspaceScope"
            :workspace-name="workspaceName || t('syncManagement.thisWorkspace')"
            :exchange="sync.exchange"
          />
          <SyncSetupSettings
            v-else-if="page === 'sync' && workspaceScope && sync"
            :key="workspaceScope"
            :scope="workspaceScope"
            :status="sync.status"
            :transfer="sync.transfer"
            @status="emit('syncStatus', workspaceScope, $event)"
          />
          <SyncPairingApprover
            v-if="
              page === 'sync' &&
              !mobile &&
              workspaceScope &&
              workspaceName &&
              (sync?.status === 'published' || sync?.status === 'linked')
            "
            :key="`pairing:${workspaceScope}`"
            :scope="workspaceScope"
            :workspace="workspaceName"
          />
          <SyncRecoveryKeySettings
            v-if="
              page === 'sync' &&
              workspaceScope &&
              (replacementAvailable ||
                sync?.status === 'published' ||
                sync?.status === 'linked')
            "
            :key="`recovery-${workspaceScope}`"
            :scope="workspaceScope"
          />
          <SyncManagementSettings
            v-if="
              page === 'sync' &&
              !mobile &&
              workspaceScope &&
              (replacementAvailable ||
                sync?.status === 'linked' ||
                sync?.status === 'published')
            "
            :key="`management:${workspaceScope}`"
            :scope="workspaceScope"
            :workspace-name="workspaceName || t('syncManagement.thisWorkspace')"
          />
          <SyncRestartSettings
            v-if="
              page === 'sync' &&
              !mobile &&
              workspaceScope &&
              (sync?.status === 'published' || sync?.status === 'linked')
            "
            :key="`restart:${workspaceScope}`"
            :scope="workspaceScope"
          />
          <UpdateSettings v-if="page === 'updates' && updates.supported" />
          <AboutSituate v-if="page === 'about'" />
          <section
            v-if="page === 'analytics'"
            class="settings-group privacy-analytics"
            :aria-labelledby="`${id}-usage-analytics`"
          >
            <h3 :id="`${id}-usage-analytics`">
              {{ t("settings.analytics.title") }}
            </h3>
            <AnalyticsSettings />
          </section>
          <ExperimentalSettings
            v-if="page === 'experimental'"
            :key="workspaceScope"
            :workspace-scope="workspaceScope"
            connection="google"
            :plugins="plugins"
            :on-migrate-gmail="onMigrateGmail"
          />
          <SoundSettings v-if="page === 'sounds'" />
          <DictationSettings v-if="page === 'dictation'" />
          <WorkspaceContextSettings
            v-if="page === 'context' && workspaceScope"
            :key="workspaceScope"
            :scope="workspaceScope"
            :focus-document="focusWorkspaceDocument"
            :start-chat="providerWorkspace ? undefined : onWorkspaceContextChat"
            @navigate="emit('navigate', $event)"
          />
          <AppearanceSettings
            v-if="page === 'appearance'"
            :key="workspaceScope"
            :workspace-scope="workspaceScope"
            :accent="accent ?? 'violet'"
            :workspace-name="workspaceName ?? ''"
            :available="!!appearance"
            :writable="appearance?.writable ?? false"
            :loading="appearanceLoading ?? false"
            :saving="appearanceSaving ?? false"
            :error="appearanceError ?? ''"
            workspace-themes
            :themes="themes"
            :selected-theme="selectedTheme"
            :theme-busy="themeBusy"
            @select="emit('accent', $event)"
            @theme="emit('theme', $event)"
            @retry="emit('retryAppearance')"
          />
          <template v-else-if="page === 'formats'">
            <SituateLoading
              v-if="loading && !snapshot"
              placement="inline"
              pending
              :label="t('localization.loading')"
            />
            <div v-if="error" class="settings-error" role="alert">
              <p>{{ t(error) }}</p>
              <SituateButton
                variant="plain"
                type="button"
                :disabled="loading || saving"
                @click="emit('retry')"
              >
                {{ t("localization.retry") }}
              </SituateButton>
            </div>
            <p v-if="snapshot && !snapshot.writable">
              {{ t("localization.readOnly") }}
            </p>
            <template v-if="snapshot">
              <section
                class="settings-group"
                :aria-labelledby="`language-heading-${id}`"
              >
                <h3 :id="`language-heading-${id}`">
                  {{ t("settings.language.heading") }}
                </h3>
                <div class="setting-row">
                  <div>
                    <label :for="`settings-language-${id}`">{{
                      t("settings.language.label")
                    }}</label>
                    <p :id="`language-help-${id}`">
                      {{ t("settings.language.help") }}
                    </p>
                  </div>
                  <SituateSelect
                    :id="`settings-language-${id}`"
                    :value="snapshot.language"
                    :disabled="saving || loading || !snapshot.writable"
                    :aria-describedby="`language-help-${id}`"
                    @change="change('language', $event)"
                  >
                    <option value="en">
                      {{ t("settings.language.english") }}
                    </option>
                    <option value="de">
                      {{ t("settings.language.german") }}
                    </option>
                  </SituateSelect>
                </div>
              </section>
              <section
                class="settings-group"
                :aria-labelledby="`formats-heading-${id}`"
              >
                <h3 :id="`formats-heading-${id}`">
                  {{ t("settings.formats.heading") }}
                </h3>
                <div class="setting-row">
                  <label :for="`settings-time-${id}`">{{
                    t("settings.formats.time.label")
                  }}</label
                  ><SituateSelect
                    :id="`settings-time-${id}`"
                    :value="snapshot.formats.time"
                    :disabled="saving || loading || !snapshot.writable"
                    @change="change('time', $event)"
                    ><option value="24">
                      {{ t("settings.formats.time.24") }}
                    </option>
                    <option value="12">
                      {{ t("settings.formats.time.12") }}
                    </option></SituateSelect
                  >
                </div>
                <div class="setting-row">
                  <label :for="`settings-date-${id}`">{{
                    t("settings.formats.date.label")
                  }}</label
                  ><SituateSelect
                    :id="`settings-date-${id}`"
                    :value="snapshot.formats.date"
                    :disabled="saving || loading || !snapshot.writable"
                    @change="change('date', $event)"
                    ><option
                      v-for="item in dates"
                      :key="item.value"
                      :value="item.value"
                    >
                      {{ t(item.key) }}
                    </option></SituateSelect
                  >
                </div>
                <div class="setting-row">
                  <label :for="`settings-number-${id}`">{{
                    t("settings.formats.number.label")
                  }}</label
                  ><SituateSelect
                    :id="`settings-number-${id}`"
                    :value="snapshot.formats.number"
                    :disabled="saving || loading || !snapshot.writable"
                    @change="change('number', $event)"
                    ><option
                      v-for="item in numbers"
                      :key="item.value"
                      :value="item.value"
                    >
                      {{ t(item.key) }}
                    </option></SituateSelect
                  >
                </div>
              </section>
            </template>
          </template>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.update-category-badge {
  width: 7px;
  height: 7px;
  flex: none;
  border-radius: 50%;
  background: var(--situate-accent-strong);
}
</style>
