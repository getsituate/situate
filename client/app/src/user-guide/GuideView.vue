<script setup lang="ts">
import {
  computed,
  inject,
  nextTick,
  onMounted,
  ref,
  shallowRef,
  useId,
} from "vue";
import { preferences, t } from "@situate/localization";
import {
  SituateButton,
  SituateDisclosure,
  SituateIcon,
  SituateLoading,
  SituateNotice,
} from "@situate/ui";
import SituateErrorScreen from "../components/SituateErrorScreen.vue";
import type { PresentationValue, ViewTarget } from "../layout/navigation";
import { openInNewTabKey } from "../layout/tab-navigation";
import GuideContent from "./GuideContent.vue";
import {
  guideTarget,
  loadGuide,
  type GuideCatalog,
  type GuideTarget,
  type GuideTopic,
} from "./guide";

const props = defineProps<{
  target: { contentId?: string };
  presentation?: PresentationValue;
}>();
const emit = defineEmits<{
  navigate: [target: ViewTarget];
  presentation: [value: PresentationValue];
}>();
const topicsId = useId();
const [articleId = "", sectionId] = (props.target.contentId ?? "").split("#");
const savedScroll =
  props.presentation &&
  typeof props.presentation === "object" &&
  "scroll" in props.presentation &&
  typeof props.presentation.scroll === "number"
    ? props.presentation.scroll
    : undefined;
const catalog = shallowRef<GuideCatalog>();
const loading = ref(false);
const failed = ref(false);
const guideById = computed(
  () =>
    new Map(
      catalog.value?.articles.map((original) => [
        original.id,
        preferences.value.language === "de" && original.translations?.de
          ? { ...original.translations.de, id: original.id }
          : original,
      ]),
    ),
);
const article = computed(() => guideById.value.get(articleId));
const missing = computed(
  () =>
    !!props.target.contentId &&
    (!article.value ||
      (!!sectionId &&
        !article.value.sections.some(({ id }) => id === sectionId))),
);
function localizedTopic<T extends GuideTopic>(topic: T) {
  const german = preferences.value.language === "de" && topic.translations?.de;
  return { ...topic, title: german || topic.title, lang: german ? "de" : "en" };
}
const chapters = computed(() =>
  catalog.value?.chapters.map((item) => ({
    ...localizedTopic(item),
    groups: item.groups.map(localizedTopic),
  })),
);
const chapter = computed(() =>
  chapters.value?.find(({ groups }) =>
    groups.some(({ articles }) => articles.includes(articleId)),
  ),
);
const group = computed(() =>
  chapter.value?.groups.find(({ articles }) => articles.includes(articleId)),
);
const featured = computed(
  () =>
    catalog.value?.featured.flatMap((id) => guideById.value.get(id) ?? []) ??
    [],
);
const topicsOpen = ref(false);
const topicsToggle = ref<InstanceType<typeof SituateButton>>();
const heading = ref<HTMLElement>();
const reader = ref<HTMLElement>();

async function load() {
  loading.value = true;
  try {
    catalog.value = await loadGuide();
    failed.value = false;
  } catch {
    failed.value = true;
  } finally {
    loading.value = false;
  }
  await nextTick();
  position(savedScroll);
}
onMounted(load);

function position(scroll?: number) {
  const area = reader.value;
  if (!area) return;
  const section =
    sectionId &&
    area.querySelector<HTMLElement>(`.guide-prose #${CSS.escape(sectionId)}`);
  if (scroll !== undefined) area.scrollTop = scroll;
  else if (section) {
    area.scrollTop +=
      section.getBoundingClientRect().top -
      area.getBoundingClientRect().top -
      16;
  } else area.scrollTop = 0;
  if (document.activeElement === document.body) {
    if (section && scroll === undefined) {
      section.tabIndex = -1;
      section.focus({ preventScroll: true });
    } else heading.value?.focus({ preventScroll: true });
  }
}
const openInNewTab = inject(openInNewTabKey, undefined);
function open(destination: GuideTarget = {}, inNewTab = false) {
  const target = guideTarget(destination);
  if (inNewTab) openInNewTab?.(target);
  else if (target.contentId === props.target.contentId) {
    if (topicsOpen.value) closeTopics();
    position();
  } else emit("navigate", target);
}
function closeTopics(event?: KeyboardEvent) {
  if (
    !topicsOpen.value ||
    !topicsToggle.value?.element?.getClientRects().length
  )
    return;
  event?.stopPropagation();
  topicsOpen.value = false;
  topicsToggle.value.focus();
}
</script>

<template>
  <div class="guide-view" @keydown.esc="closeTopics">
    <SituateErrorScreen
      v-if="failed || (catalog && missing)"
      :title="t('userGuide.unavailableTitle')"
      :message="t(failed ? 'userGuide.readFailed' : 'userGuide.articleMissing')"
    >
      <template #actions>
        <SituateButton v-if="failed" :busy="loading" @click="load">{{
          t("layoutHost.retry")
        }}</SituateButton>
        <SituateButton v-else @click="open()">{{
          t("userGuide.allGuides")
        }}</SituateButton>
        <SituateButton
          variant="secondary"
          @click="emit('navigate', { kind: 'empty' })"
          >{{ t("layoutHost.chooseView") }}</SituateButton
        >
      </template>
    </SituateErrorScreen>
    <SituateLoading
      v-else-if="!catalog"
      class="guide-loading"
      pending
      :label="t('layoutHost.openingView')"
    />
    <div v-else class="guide-layout">
      <div class="guide-compact-bar">
        <SituateButton
          ref="topicsToggle"
          variant="ghost"
          size="small"
          :aria-controls="topicsId"
          :aria-expanded="topicsOpen"
          @click="topicsOpen = !topicsOpen"
        >
          <SituateIcon name="notes" />{{ t("userGuide.allTopics")
          }}<SituateIcon name="chevron" />
        </SituateButton>
      </div>
      <nav
        :id="topicsId"
        class="guide-topics"
        :class="{ 'topics-open': topicsOpen }"
        :aria-label="t('userGuide.topics')"
      >
        <SituateButton
          variant="plain"
          class="guide-topic-row"
          :aria-current="!article ? 'page' : undefined"
          @click="open()"
        >
          <SituateIcon name="notes" />{{ t("userGuide.allGuides") }}
        </SituateButton>
        <SituateDisclosure
          v-for="(item, chapterIndex) in chapters"
          :key="item.id"
          class="guide-chapter"
          :open="article ? item === chapter : chapterIndex === 0"
        >
          <template #label
            ><span :lang="item.lang" data-localization-content="identity">{{
              item.title
            }}</span></template
          >
          <SituateDisclosure
            v-for="(subgroup, groupIndex) in item.groups"
            :key="subgroup.id"
            class="guide-group"
            :open="
              article
                ? subgroup === group
                : chapterIndex === 0 && groupIndex === 0
            "
          >
            <template #label
              ><span
                :lang="subgroup.lang"
                data-localization-content="identity"
                >{{ subgroup.title }}</span
              ></template
            >
            <ul>
              <li v-for="id in subgroup.articles" :key="id">
                <SituateButton
                  variant="plain"
                  class="guide-topic-row guide-article-row"
                  :lang="guideById.get(id)?.lang"
                  :aria-current="id === articleId ? 'page' : undefined"
                  data-localization-content="identity"
                  @click="open({ article: id })"
                  @mousedown.middle.prevent="open({ article: id }, true)"
                  >{{ guideById.get(id)?.title }}</SituateButton
                >
              </li>
            </ul>
          </SituateDisclosure>
        </SituateDisclosure>
      </nav>
      <div
        ref="reader"
        class="guide-reader"
        @scroll.passive="
          emit('presentation', {
            scroll: ($event.currentTarget as HTMLElement).scrollTop,
          })
        "
      >
        <article class="guide-page">
          <p v-if="chapter && group" class="guide-path">
            <span :lang="chapter.lang" data-localization-content="identity">{{
              chapter.title
            }}</span>
            /
            <span :lang="group.lang" data-localization-content="identity">{{
              group.title
            }}</span>
          </p>
          <h1
            ref="heading"
            tabindex="-1"
            :lang="article?.lang"
            :data-localization-content="article ? 'identity' : undefined"
          >
            {{ article?.title ?? t("userGuide.title") }}
          </h1>
          <template v-if="article">
            <SituateNotice
              v-if="preferences.language === 'de' && article.lang === 'en'"
              class="guide-language"
            >
              {{ t("userGuide.englishFallback") }}
            </SituateNotice>
            <div :lang="article.lang">
              <p class="guide-summary" data-localization-content="identity">
                {{ article.summary }}
              </p>
              <GuideContent :article="article" @open="open" />
            </div>
          </template>
          <section v-else-if="featured.length" class="guide-featured">
            <h2>{{ t("userGuide.startHere") }}</h2>
            <ul>
              <li v-for="(item, index) in featured" :key="item.id">
                <SituateButton
                  variant="plain"
                  class="guide-recommendation"
                  :class="{ 'guide-lead': index === 0 }"
                  :aria-labelledby="`${topicsId}-${item.id}`"
                  :aria-describedby="`${topicsId}-${item.id}-summary`"
                  :lang="item.lang"
                  @click="open({ article: item.id })"
                  @mousedown.middle.prevent="open({ article: item.id }, true)"
                >
                  <span>
                    <strong
                      :id="`${topicsId}-${item.id}`"
                      data-localization-content="identity"
                      >{{ item.title }}</strong
                    >
                    <span
                      :id="`${topicsId}-${item.id}-summary`"
                      data-localization-content="identity"
                      >{{ item.summary }}</span
                    >
                  </span>
                  <SituateIcon name="forward" />
                </SituateButton>
              </li>
            </ul>
          </section>
        </article>
      </div>
    </div>
  </div>
</template>

<style scoped>
.guide-view {
  container: guide-pane / inline-size;
  height: 100%;
  min-width: 0;
  min-height: 0;
  background: var(--situate-surface);
  color: var(--situate-ink);
}
.guide-loading {
  height: 100%;
}
.guide-layout {
  display: grid;
  grid-template-columns: minmax(12rem, 26%) minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr);
  height: 100%;
}
.guide-compact-bar {
  display: none;
}
.guide-topics,
.guide-reader {
  min-width: 0;
  overflow: auto;
  overscroll-behavior: contain;
}
.guide-topics {
  padding: var(--situate-space-4);
  border-inline-end: var(--situate-stroke-divider) solid var(--situate-line);
  background: var(--situate-paper);
  font-size: var(--situate-text-small);
}
.guide-view ul {
  list-style: none;
  margin: 0;
  padding: 0;
}
.guide-chapter {
  margin-block-start: var(--situate-space-2);
}
.guide-chapter > :deep(summary) {
  font-weight: var(--situate-weight-heading);
}
.guide-group {
  margin-inline-start: var(--situate-space-3);
}
.guide-group > :deep(summary) {
  color: var(--situate-muted);
}
.guide-topic-row,
.guide-recommendation {
  appearance: none;
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  width: 100%;
  min-width: 0;
  min-height: var(--situate-target-min);
  padding: var(--situate-space-2) var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-small);
  background: transparent;
  box-shadow: none;
  color: var(--situate-ink);
  font: inherit;
  text-align: start;
  overflow-wrap: anywhere;
  cursor: pointer;
}
.guide-topic-row > svg,
.guide-recommendation > svg {
  flex: 0 0 1em;
}
.guide-article-row {
  padding-inline-start: var(--situate-space-5);
}
.guide-topic-row[aria-current="page"] {
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-ink);
  font-weight: var(--situate-weight-emphasis);
}
.guide-topic-row:hover,
.guide-recommendation:hover,
.guide-topics :deep(summary:hover) {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
.guide-topic-row:focus-visible,
.guide-recommendation:focus-visible,
.guide-page h1:focus-visible {
  outline: var(--situate-stroke-focus) solid
    var(--situate-accent-strong, var(--situate-cobalt));
  outline-offset: var(--situate-focus-offset);
}
.guide-page {
  max-width: 46rem;
  margin-inline: auto;
  padding: var(--situate-space-8) clamp(1.25rem, 5cqi, 3rem)
    var(--situate-space-12);
  overflow-wrap: anywhere;
}
.guide-page h1 {
  margin: 0;
  font-size: var(--situate-text-title);
  font-weight: var(--situate-weight-heading);
  line-height: 1.2;
}
.guide-path {
  margin: 0 0 var(--situate-space-2);
}
.guide-path,
.guide-recommendation span span {
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
}
.guide-language {
  margin-block-start: var(--situate-space-4);
}
.guide-summary {
  margin-block: var(--situate-space-4) var(--situate-space-6);
  color: var(--situate-muted);
  line-height: 1.55;
}
.guide-featured {
  margin-block-start: var(--situate-space-7);
}
.guide-featured h2 {
  margin: 0 0 var(--situate-space-3);
  font-size: var(--situate-text-lead);
  font-weight: var(--situate-weight-heading);
}
.guide-recommendation {
  justify-content: space-between;
  padding: var(--situate-space-3) var(--situate-space-4);
}
.guide-recommendation strong,
.guide-recommendation span span {
  display: block;
}
.guide-recommendation span span {
  margin-block-start: var(--situate-space-1);
  line-height: 1.45;
}
.guide-lead {
  margin-block-end: var(--situate-space-2);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  background: var(--situate-paper);
}
.guide-featured li:nth-child(n + 3) {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
@container guide-pane (width < 44rem) {
  .guide-layout {
    grid-template: auto auto minmax(0, 1fr) / minmax(0, 1fr);
  }
  .guide-compact-bar {
    grid-row: 1;
    display: flex;
    padding-inline: var(--situate-space-3);
    border-block-end: var(--situate-stroke-divider) solid var(--situate-line);
  }
  .guide-topics {
    grid-row: 2;
    display: none;
    border-inline-end: 0;
  }
  .guide-topics.topics-open {
    display: block;
    max-height: min(17rem, 35vh);
    border-block-end: var(--situate-stroke-divider) solid var(--situate-line);
  }
  .guide-reader {
    grid-row: 3;
  }
  .guide-page {
    padding-block-start: var(--situate-space-5);
  }
  .guide-page h1 {
    font-size: var(--situate-text-heading);
  }
}
</style>
