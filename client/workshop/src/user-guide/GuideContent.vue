<script setup lang="ts">
import { manual, type GuideArticle, type GuideTarget } from "./manual";

const props = defineProps<{ article: GuideArticle }>();
const emit = defineEmits<{ open: [target: GuideTarget] }>();

function followLink(event: MouseEvent) {
  if (!(event.target instanceof Element)) return;
  const href = event.target.closest("a")?.getAttribute("href");
  if (!href) return;
  event.preventDefault();
  if (event.button > 1) return;
  if (manual.externalLinks?.includes(href)) {
    window.open(href, "_blank", "noopener,noreferrer");
    return;
  }
  const target = /^(?:([a-z][a-z\d-]*)\.html)?(?:#([a-z][a-z\d-]*))?$/.exec(
    href,
  );
  if (target)
    emit("open", {
      article: target[1] ?? props.article.id,
      section: target[2],
    });
}
</script>

<template>
  <div
    class="guide-prose"
    @click="followLink"
    @auxclick="followLink"
    v-html="article.html"
  ></div>
</template>

<style scoped>
.guide-prose {
  container-type: inline-size;
  max-width: 65ch;
  color: var(--situate-ink);
  font-size: 15px;
  line-height: 1.65;
  overflow-wrap: anywhere;
}

.guide-prose :deep(p) {
  margin: 0 0 0.8em;
}

.guide-prose :deep(.sect1) {
  margin-top: 28px;
}

.guide-prose :deep(h2) {
  width: fit-content;
  margin-bottom: 12px;
  scroll-margin-block-start: 52px;
  outline-offset: var(--situate-focus-offset);
}

.guide-prose :deep(a) {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  text-underline-offset: 0.17em;
}

.guide-prose :deep(ol) {
  padding-inline-start: 1.55em;
}

.guide-prose :deep(.admonitionblock) {
  display: grid;
  gap: var(--situate-space-1);
  margin-block: var(--situate-space-6);
  padding: var(--situate-space-3) var(--situate-space-4);
  border-radius: var(--situate-radius-note);
  background: var(--situate-paper);
}

.guide-prose :deep(.admonitionblock.tip) {
  background: var(--situate-note);
}

.guide-prose :deep(.admonitionblock.note) {
  padding: 0;
  background: none;
}

.guide-prose :deep(.admonitionblock:is(.important, .caution, .warning)) {
  background: color-mix(
    in srgb,
    var(--situate-peach) 30%,
    var(--situate-surface)
  );
}

.guide-prose :deep(.guide-callout-label) {
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}

.guide-prose :deep(.guide-callout-body > .title) {
  margin-block-end: var(--situate-space-1);
  font-weight: var(--situate-weight-emphasis);
}

.guide-prose :deep(.guide-callout-body > .paragraph:last-child > p) {
  margin-block-end: 0;
}

@container (min-width: 31rem) {
  .guide-prose :deep(.admonitionblock) {
    grid-template-columns: minmax(0, var(--situate-space-16)) minmax(0, 1fr);
    gap: var(--situate-space-3);
    align-items: first baseline;
  }
}

.guide-prose :deep(pre) {
  margin: 16px 0;
  padding: 12px 14px;
  border-radius: 10px;
  background: var(--situate-paper);
  font-size: 13px;
  white-space: pre-wrap;
}

.guide-prose :deep(table.tableblock) {
  width: 100%;
  margin: 16px 0;
  border-collapse: collapse;
  font-size: 14px;
}

.guide-prose :deep(th),
.guide-prose :deep(td) {
  padding: 8px 8px 8px 0;
  border-bottom: 1px solid var(--situate-line);
  vertical-align: top;
  text-align: start;
}

.guide-prose :deep(.guide-path-comparison > .content) {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 15rem), 1fr));
  gap: 12px;
  margin-block: 20px;
}

.guide-prose :deep(.guide-path-panel) {
  padding: 14px;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  background: var(--situate-paper);
}

.guide-prose :deep(.guide-path-incomplete) {
  background: color-mix(
    in srgb,
    var(--situate-peach) 26%,
    var(--situate-surface)
  );
}

.guide-prose :deep(.guide-path-panel > .title) {
  margin-block-end: 10px;
  font-weight: 650;
}

.guide-prose :deep(.guide-path-panel :is(ul, p)) {
  margin: 0;
}

.guide-prose :deep(.guide-path-panel ul) {
  padding: 0;
  font-size: 14px;
}

.guide-prose :deep(.guide-path-panel li::marker) {
  color: transparent;
}

.guide-prose :deep(.guide-path-panel code) {
  font-family: var(--situate-font-mono);
}

.guide-prose :deep(.guide-path-panel .ulist .ulist) {
  margin-inline-start: 4px;
  padding-inline-start: 12px;
  border-inline-start: 1px solid var(--situate-line);
}

.guide-prose :deep(.guide-path-panel li + li) {
  margin-block-start: 4px;
}

.guide-prose :deep(.guide-path-panel em) {
  font-size: 13px;
  font-style: normal;
}

.guide-prose :deep(td p) {
  padding: 0;
  margin: 0;
  border: 0;
}
</style>

<style src="./formatting/reading.css"></style>
