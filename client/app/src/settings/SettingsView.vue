<script setup lang="ts">
import {
  computed,
  defineAsyncComponent,
  nextTick,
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
import type { Accent, AppearanceSnapshot } from "./accents";
import type { WorkspaceTheme } from "./theme-tokens";
import type { WorkspaceAiSettings } from "../ai/settings";
import type { PluginRuntime } from "../plugins/runtime";
import { connectionGuideTarget, guideTarget } from "../user-guide/guide";
import type { ViewTarget } from "../layout/navigation";
import "./settings.css";
const AiSettings = defineAsyncComponent(() => import("./AiSettings.vue"));
const props = defineProps<{
  mobile?: boolean;
  workspaceScope?: string;
  plugins?: Promise<PluginRuntime | undefined>;
  onMigrateGmail?: (assignment: string) => Promise<void>;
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
  presentation?: PresentationValue;
  incidentHistory?: IncidentHistory;
  incidentRequest?: DiagnosticIncident;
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
  presentation: [value: PresentationValue];
  incidentReviewed: [];
}>();
const id = useId();
const pages = [
  "formats",
  "appearance",
  "shortcuts",
  "ai",
  "dictation",
  "updates",
  "analytics",
  "incidents",
  "experimental",
  "about",
] as const;
type SettingsPage = (typeof pages)[number];
const headings = computed(() => ({
  formats: t("settings.formats.title"),
  appearance: t("settings.appearance.title"),
  shortcuts: t("shortcuts.title"),
  ai: t("settings.ai.title"),
  dictation: t("dictation.title"),
  updates: t("updates.title"),
  analytics: t("settings.privacy.title"),
  incidents: t("diagnostics.title"),
  experimental: t("settings.experimental.title"),
  about: t("releaseHistory.about"),
}));
const detail = ref(false);
const page = ref<SettingsPage>("formats");
const shortcutSearch = ref("");
const diagnosticPageVisit = ref(0);
function retainPage() {
  emit("presentation", {
    page: page.value,
    detail: detail.value,
    ...(page.value === "shortcuts" && shortcutSearch.value
      ? { shortcutSearch: shortcutSearch.value }
      : {}),
  });
}
function updateShortcutSearch(search: string) {
  shortcutSearch.value = search.slice(0, 128);
  retainPage();
}
const aiVisited = ref(false);
watch(
  () => props.presentation,
  (value) => {
    if (!value || typeof value !== "object" || !("page" in value)) return;
    const restored =
      value.page === "diagnostics" && !props.mobile
        ? "ai"
        : pages.find((candidate) => candidate === value.page);
    if (
      !restored ||
      (restored === "shortcuts" &&
        (props.mobile || !props.shortcuts?.platform)) ||
      (restored === "updates" && !updates.supported) ||
      (restored === "dictation" && !dictation.supported) ||
      (restored === "analytics" && analyticsPreference.value === null)
    )
      return;
    page.value = restored;
    detail.value = "detail" in value && value.detail === true;
    if (restored === "shortcuts")
      shortcutSearch.value =
        "shortcutSearch" in value && typeof value.shortcutSearch === "string"
          ? value.shortcutSearch.slice(0, 128)
          : "";
    if (restored === "ai") aiVisited.value = true;
  },
  { immediate: true },
);
watch(
  () => props.workspaceScope,
  () => {
    aiVisited.value = page.value === "ai";
  },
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
watch(
  () => updates.supported,
  (supported) => {
    if (!supported && page.value === "updates") void openPage("formats");
  },
);
async function openPage(value: SettingsPage): Promise<void> {
  if (value === "ai") aiVisited.value = true;
  if (value === "incidents") diagnosticPageVisit.value++;
  page.value = value;
  detail.value = true;
  retainPage();
  await nextTick();
  title.value?.focus();
}
async function back(): Promise<void> {
  detail.value = false;
  retainPage();
  await nextTick();
  const selected = {
    formats: category,
    appearance: appearanceCategory,
    shortcuts: shortcutCategory,
    ai: aiCategory,
    dictation: dictationCategory,
    updates: updatesCategory,
    experimental: experimentalCategory,
    about: aboutCategory,
    analytics: analyticsCategory,
    incidents: incidentCategory,
  };
  selected[page.value].value?.focus();
}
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
          variant="plain"
          ref="aiCategoryControl"
          type="button"
          :aria-current="page === 'ai' ? 'page' : undefined"
          @click="openPage('ai')"
        >
          <span class="category-symbol" aria-hidden="true">{{
            t("settings.aiAccess.symbol")
          }}</span
          ><span>{{ t("settings.ai.title") }}</span>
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
            @connection-help="emit('navigate', connectionGuideTarget)"
          >
            <ModelDiagnosticsSettings v-if="page === 'ai' && !mobile" />
          </AiSettings>
          <DiagnosticsSettings
            v-if="page === 'incidents'"
            :key="diagnosticPageVisit"
            :history="incidentHistory"
            :requested="incidentRequest"
            :mobile="mobile"
            @reviewed="emit('incidentReviewed')"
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
          <DictationSettings v-if="page === 'dictation'" />
          <AppearanceSettings
            v-if="page === 'appearance'"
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
