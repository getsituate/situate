<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from "vue";
import { preferences, t } from "@situate/localization";
import { SituateButton, SituateIcon } from "@situate/ui";
import GuideContent from "./GuideContent.vue";
import type { GuideCatalog, GuideTarget } from "./guide";

const props = defineProps<{
  entry: GuideTarget;
  catalog: GuideCatalog;
  backLabel: string;
}>();
const emit = defineEmits<{ close: [] }>();
const selection = ref(props.entry.article);
const guideById = computed(
  () =>
    new Map(
      props.catalog.articles.map((original) => [
        original.id,
        preferences.value.language === "de" && original.translations?.de
          ? { ...original.translations.de, id: original.id }
          : original,
      ]),
    ),
);
const article = computed(() => guideById.value.get(selection.value ?? ""));
const path = computed(() => {
  for (const chapter of props.catalog.chapters) {
    const group = chapter.groups.find(({ articles }) =>
      articles.includes(selection.value ?? ""),
    );
    if (group) return [chapter.title, group.title].join(" / ");
  }
  return "";
});
const featured = computed(() =>
  props.catalog.featured.flatMap((id) => guideById.value.get(id) ?? []),
);
const topicsOpen = ref(false);
const topicsToggle = ref<InstanceType<typeof SituateButton>>();
const topics = ref<HTMLElement>();
const heading = ref<HTMLElement>();
const reader = ref<HTMLElement>();

async function open(target: GuideTarget) {
  if (target.article && !guideById.value.has(target.article)) return;
  selection.value = target.article;
  topicsOpen.value = false;
  await nextTick();
  const current = topics.value?.querySelector('[aria-current="page"]');
  for (
    let parent = current?.closest("details");
    parent;
    parent = parent.parentElement?.closest("details")
  ) {
    parent.open = true;
  }
  if (topics.value && current && current.getClientRects().length) {
    const { top, bottom } = current.getBoundingClientRect();
    const bounds = topics.value.getBoundingClientRect();
    if (top < bounds.top) topics.value.scrollTop += top - bounds.top;
    else if (bottom > bounds.bottom)
      topics.value.scrollTop += bottom - bounds.bottom;
  }
  const area = reader.value;
  if (!area) return;
  const section =
    target.section &&
    area.querySelector<HTMLElement>(
      `.guide-prose #${CSS.escape(target.section)}`,
    );
  if (section) {
    section.tabIndex = -1;
    section.focus({ preventScroll: true });
    area.scrollTop +=
      section.getBoundingClientRect().top -
      area.getBoundingClientRect().top -
      24;
  } else {
    area.scrollTop = 0;
    heading.value?.focus({ preventScroll: true });
  }
}

onMounted(() => void open(props.entry));
function back(): boolean {
  if (
    !topicsOpen.value ||
    !topicsToggle.value?.element?.getClientRects().length
  )
    return false;
  topicsOpen.value = false;
  topicsToggle.value.focus();
  return true;
}
defineExpose({ back });
</script>

<template>
  <section class="guide-view">
    <header class="guide-toolbar">
      <SituateButton variant="plain" class="guide-back" @click="emit('close')">
        <SituateIcon name="back" />
        {{ backLabel }}
      </SituateButton>
      <SituateButton
        ref="topicsToggle"
        variant="secondary"
        size="small"
        class="guide-topics-toggle"
        aria-controls="user-guide-topics"
        :aria-expanded="topicsOpen"
        @click="topicsOpen = !topicsOpen"
        >{{ t("userGuide.allTopics") }}</SituateButton
      >
    </header>
    <div class="guide-layout" :class="{ 'topics-open': topicsOpen }">
      <nav
        id="user-guide-topics"
        ref="topics"
        class="guide-topics"
        :aria-label="t('userGuide.topics')"
      >
        <SituateButton
          variant="plain"
          class="guide-topic-home"
          :aria-current="!article ? 'page' : undefined"
          @click="open({})"
        >
          {{ t("userGuide.allGuides") }}
        </SituateButton>
        <details
          v-for="(chapter, chapterIndex) in catalog.chapters"
          :key="chapter.id"
          :open="!entry.article && chapterIndex === 0"
        >
          <summary lang="en" data-localization-content="identity">
            {{ chapter.title }}
          </summary>
          <details
            v-for="(group, groupIndex) in chapter.groups"
            :key="group.id"
            :open="!entry.article && chapterIndex === 0 && groupIndex === 0"
          >
            <summary lang="en" data-localization-content="identity">
              {{ group.title }}
            </summary>
            <ul>
              <li v-for="id in group.articles" :key="id">
                <SituateButton
                  variant="plain"
                  class="guide-topic-link"
                  :lang="guideById.get(id)?.lang"
                  :aria-current="id === selection ? 'page' : undefined"
                  data-localization-content="identity"
                  @click="open({ article: id })"
                >
                  {{ guideById.get(id)?.title }}
                </SituateButton>
              </li>
            </ul>
          </details>
        </details>
      </nav>
      <div ref="reader" class="guide-reader">
        <article class="guide-page" :class="{ 'guide-page--article': article }">
          <p
            v-if="article"
            class="guide-path"
            lang="en"
            data-localization-content="identity"
          >
            {{ path }}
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
            <p
              v-if="preferences.language === 'de' && article.lang === 'en'"
              class="guide-language"
            >
              {{ t("userGuide.englishFallback") }}
            </p>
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
              <li
                v-for="(item, index) in featured"
                :key="item.id"
                :class="{ 'guide-featured-primary': index === 0 }"
              >
                <SituateButton
                  variant="plain"
                  class="guide-featured-link"
                  :lang="item.lang"
                  :aria-labelledby="`guide-title-${item.id}`"
                  :aria-describedby="`guide-summary-${item.id}`"
                  @click="open({ article: item.id })"
                >
                  <span>
                    <strong
                      :id="`guide-title-${item.id}`"
                      data-localization-content="identity"
                      >{{ item.title }}</strong
                    >
                    <span
                      :id="`guide-summary-${item.id}`"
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
  </section>
</template>

<style scoped>
.guide-view {
  height: 100%;
  padding-block-end: var(--app-safe-area-bottom, env(safe-area-inset-bottom));
  display: grid;
  grid-template-rows: auto minmax(0, 1fr);
  color: var(--situate-ink);
  background: var(--situate-surface);
}
.guide-toolbar {
  display: flex;
  min-height: 58px;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: max(6px, env(safe-area-inset-top)) clamp(16px, 3vw, 36px) 6px;
  border-block-end: 1px solid var(--situate-line);
}
.guide-back {
  display: inline-flex;
  min-height: 44px;
  align-items: center;
  gap: 6px;
  padding-inline: 0 8px;
  font-size: 14px;
}
.guide-back:hover {
  text-decoration: underline;
}
.guide-back .situate-icon,
.guide-featured-link .situate-icon {
  width: 16px;
  height: 16px;
}
.guide-topics-toggle {
  display: none;
}
.guide-layout {
  display: grid;
  grid-template-columns: clamp(220px, 25vw, 286px) minmax(0, 1fr);
  min-height: 0;
}
.guide-topics {
  min-height: 0;
  overflow: auto;
  overscroll-behavior: contain;
  background: var(--situate-paper);
  border-inline-end: 1px solid var(--situate-line);
  padding: 20px 16px;
}
.guide-topics ul,
.guide-featured ul {
  margin: 0;
  padding: 0;
  list-style: none;
}
.guide-topics > details {
  border-block-end: 1px solid var(--situate-line);
}
.guide-topics details details {
  margin-inline-start: 12px;
}
.guide-topics summary,
.guide-topics button {
  min-height: 40px;
  line-height: 1.35;
  overflow-wrap: anywhere;
}
.guide-topics summary {
  align-content: center;
  padding-block: 6px;
  font-size: 14px;
  cursor: pointer;
}
.guide-topics > details > summary {
  font-weight: 650;
}
.guide-topics details details > summary {
  color: var(--situate-muted);
}
.guide-topic-link,
.guide-topic-home {
  display: block;
  padding: 6px 10px;
  width: 100%;
  border-radius: 8px;
  text-align: start;
}
.guide-topics .guide-topic-link {
  font-size: 13px;
}
.guide-topics .guide-topic-home {
  margin-block-end: 10px;
  font-size: 14px;
  font-weight: 650;
}
.guide-topics button:hover {
  background: var(--situate-surface);
}
.guide-topics button[aria-current="page"] {
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  font-weight: 650;
}
.guide-reader {
  overflow: auto;
  overscroll-behavior: contain;
  min-width: 0;
}
.guide-page {
  width: min(100%, 740px);
  margin-inline: auto;
  padding: clamp(24px, 5vw, 64px) clamp(24px, 4vw, 56px) 64px;
  overflow-wrap: anywhere;
}
.guide-page h1 {
  width: fit-content;
  margin: 0 0 16px;
  font-size: clamp(28px, 4vw, 44px);
  line-height: 1.12;
  letter-spacing: -0.04em;
}
.guide-page--article h1 {
  max-width: 24ch;
  font-size: clamp(27px, 3.5vw, 38px);
}
.guide-path,
.guide-summary,
.guide-language {
  color: var(--situate-muted);
}
.guide-path {
  margin: 0 0 14px;
  font-size: 13px;
}
.guide-language {
  margin: 0 0 var(--situate-space-3);
  font-size: var(--situate-text-caption);
}
.guide-summary {
  margin: 0 0 28px;
  font-size: 16px;
  line-height: 1.6;
}
.guide-featured {
  margin-top: 36px;
}
.guide-featured h2 {
  margin: 0 0 12px;
  font-size: 17px;
}
.guide-featured li {
  border-block-end: 1px solid var(--situate-line);
}
.guide-featured-link {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  width: 100%;
  min-height: 64px;
  padding: 12px 4px;
  text-align: start;
}
.guide-featured-link:hover {
  background: var(--situate-paper);
}
.guide-featured li.guide-featured-primary {
  margin-bottom: 6px;
  border: 0;
}
.guide-featured-primary .guide-featured-link {
  min-height: 76px;
  padding: 14px 16px;
  border-radius: var(--situate-radius-inset);
  background: color-mix(
    in srgb,
    var(--situate-sky) 17%,
    var(--situate-surface)
  );
}
.guide-featured-primary .guide-featured-link:hover {
  background: color-mix(
    in srgb,
    var(--situate-sky) 23%,
    var(--situate-surface)
  );
}
.guide-featured-primary strong {
  font-size: 17px;
}
.guide-featured-link span span {
  display: block;
  margin-top: 4px;
  color: var(--situate-muted);
  font-size: 13px;
}
@media (max-width: 640px) {
  .guide-topics-toggle {
    display: inline-flex;
  }
  .guide-layout {
    grid-template-columns: minmax(0, 1fr);
  }
  .guide-topics,
  .topics-open .guide-reader {
    display: none;
  }
  .topics-open .guide-topics {
    display: block;
    border: 0;
  }
}
</style>
