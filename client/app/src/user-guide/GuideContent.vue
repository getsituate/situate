<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import { ref } from "vue";
import ErrorDialog from "../errors/ErrorDialog.vue";
import approvedExternalLinks from "./content/external-links.json";
import type { GuideArticle, GuideTarget } from "./guide";

const props = defineProps<{ article: GuideArticle }>();
const emit = defineEmits<{ open: [target: GuideTarget] }>();

const linkError = ref("");

async function followLink(event: MouseEvent) {
  if (!(event.target instanceof Element)) return;
  const href = event.target.closest("a")?.getAttribute("href");
  if (!href) return;
  event.preventDefault();
  if (event.button > 1) return;
  if (approvedExternalLinks.includes(href)) {
    try {
      await invoke("open_web_link", { href });
    } catch {
      linkError.value = t("native.files.external.openFailed");
    }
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
    data-localization-content="external"
    @click="followLink"
    @auxclick="followLink"
    v-html="article.html"
  ></div>
  <ErrorDialog
    :open="!!linkError"
    :message="linkError"
    @dismiss="linkError = ''"
  />
</template>

<style src="../../../../design/brand/guide-callouts.css"></style>
<style src="../../../../design/brand/guide-reading.css"></style>

<style scoped>
.guide-prose {
  max-width: 65ch;
  color: var(--situate-ink);
  font-size: 15px;
  line-height: 1.65;
  overflow-wrap: anywhere;
}

.guide-prose :deep(img) {
  max-width: 100%;
  height: auto;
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
  outline-offset: 3px;
}

.guide-prose :deep(a) {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  text-underline-offset: 0.17em;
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
  border-radius: var(--situate-radius-inset);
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
</style>
