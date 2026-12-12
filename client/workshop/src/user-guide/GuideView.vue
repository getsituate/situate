<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from "vue";
import { SituateButton, SituateDisclosure, SituateIcon } from "../ui";
import copy from "../localization/en.user-guide.json";
import GuideContent from "./GuideContent.vue";
import { guideById, manual, type GuideTarget } from "./manual";

const props = defineProps<{ entry: GuideTarget }>();
const emit = defineEmits<{ close: [] }>();
const selection = ref(props.entry.article);
const article = computed(() => guideById.get(selection.value ?? ""));
const path = computed(() => {
  for (const chapter of manual.chapters) {
    const group = chapter.groups.find(({ articles }) =>
      articles.includes(selection.value ?? ""),
    );
    if (group) return [chapter.title, group.title];
  }
  return [];
});
const featured = manual.featured.flatMap((id) => guideById.get(id) ?? []);
const topicsOpen = ref(false);
const topicsToggle = ref<InstanceType<typeof SituateButton>>();
const topics = ref<HTMLElement>();
const heading = ref<HTMLElement>();
const reader = ref<HTMLElement>();

async function open(target: GuideTarget) {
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
  if (topics.value && current) {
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
    area.querySelector<HTMLElement>(`#${CSS.escape(target.section)}`);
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

function escape() {
  if (
    topicsOpen.value &&
    topicsToggle.value?.element?.getClientRects().length
  ) {
    topicsOpen.value = false;
    topicsToggle.value.focus();
  } else emit("close");
}
</script>

<template>
  <section
    class="guide-view"
    aria-labelledby="guide-heading"
    @keydown.esc.stop.prevent="escape"
  >
    <header class="guide-toolbar">
      <SituateButton variant="plain" class="guide-back" @click="emit('close')">
        <SituateIcon name="back" />
        {{ entry.article ? copy.backToAi : copy.backToSettings }}
      </SituateButton>
      <SituateButton
        v-if="manual.articles.length"
        ref="topicsToggle"
        variant="secondary"
        size="small"
        class="guide-topics-toggle"
        aria-controls="workshop-guide-topics"
        :aria-expanded="topicsOpen"
        @click="topicsOpen = !topicsOpen"
        >{{ copy.allTopics }}</SituateButton
      >
    </header>
    <div class="guide-layout" :class="{ 'topics-open': topicsOpen }">
      <nav
        v-if="manual.articles.length"
        id="workshop-guide-topics"
        ref="topics"
        class="guide-topics"
        :aria-label="copy.topics"
      >
        <SituateButton
          variant="plain"
          class="guide-topic-home"
          :aria-current="!article ? 'page' : undefined"
          @click="open({})"
        >
          {{ copy.allGuides }}
        </SituateButton>
        <SituateDisclosure
          v-for="(chapter, chapterIndex) in manual.chapters"
          :key="chapter.id"
          class="guide-chapter"
          :label="chapter.title"
          :open="!props.entry.article && chapterIndex === 0"
          custom-indicator
        >
          <SituateDisclosure
            v-for="(group, groupIndex) in chapter.groups"
            :key="group.id"
            class="guide-group"
            :label="group.title"
            :open="
              !props.entry.article && chapterIndex === 0 && groupIndex === 0
            "
            custom-indicator
          >
            <ul>
              <li v-for="id in group.articles" :key="id">
                <SituateButton
                  variant="plain"
                  class="guide-topic-link"
                  :aria-current="id === selection ? 'page' : undefined"
                  @click="open({ article: id })"
                >
                  {{ guideById.get(id)?.title }}
                </SituateButton>
              </li>
            </ul>
          </SituateDisclosure>
        </SituateDisclosure>
      </nav>
      <main ref="reader" class="guide-reader">
        <article
          class="guide-page"
          :class="{ 'guide-page--article': article }"
          aria-labelledby="guide-heading"
        >
          <p v-if="article" class="guide-path">{{ path.join(" / ") }}</p>
          <h1 id="guide-heading" ref="heading" tabindex="-1">
            {{ article?.title ?? copy.title }}
          </h1>
          <template v-if="article">
            <p class="guide-summary">{{ article.summary }}</p>
            <GuideContent :article="article" @open="open" />
          </template>
          <section v-else-if="featured.length" class="guide-featured">
            <h2>{{ copy.startHere }}</h2>
            <ul>
              <li
                v-for="(item, index) in featured"
                :key="item.id"
                :class="{ 'guide-featured-primary': index === 0 }"
              >
                <SituateButton
                  variant="plain"
                  class="guide-featured-link"
                  :aria-labelledby="`guide-title-${item.id}`"
                  :aria-describedby="`guide-summary-${item.id}`"
                  @click="open({ article: item.id })"
                >
                  <span>
                    <strong :id="`guide-title-${item.id}`">{{
                      item.title
                    }}</strong>
                    <span :id="`guide-summary-${item.id}`">{{
                      item.summary
                    }}</span>
                  </span>
                  <SituateIcon name="forward" />
                </SituateButton>
              </li>
            </ul>
          </section>
          <p v-else>{{ copy.unavailable }}</p>
        </article>
      </main>
    </div>
  </section>
</template>

<style scoped>
.guide-view {
  position: absolute;
  inset: 0;
  z-index: 10;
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
  padding: 6px clamp(16px, 3vw, 36px);
  border-block-end: 1px solid var(--situate-line);
}
.guide-view :where(button:not(.situate-button)) {
  font: inherit;
  color: inherit;
  border: 0;
  background: transparent;
  cursor: pointer;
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
.guide-chapter {
  border-block-end: 1px solid var(--situate-line);
}
.guide-group {
  margin-inline-start: 12px;
}
.guide-topics :deep(.situate-disclosure > summary),
.guide-topics button {
  min-height: 40px;
  line-height: 1.35;
  overflow-wrap: anywhere;
}
.guide-topics :deep(.situate-disclosure > summary) {
  padding-block: 6px;
  font-size: 14px;
}
.guide-chapter > :deep(summary) {
  font-weight: 650;
}
.guide-group > :deep(summary) {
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
  background: var(--situate-lilac);
  color: var(--situate-violet-deep);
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
.guide-summary {
  color: var(--situate-muted);
}
.guide-path {
  margin: 0 0 14px;
  font-size: 13px;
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
  border-radius: var(--situate-radius-note);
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
