<script setup lang="ts">
import MarkdownRender, { LinkNode, setCustomComponents } from "markstream-vue";
import type {
  LinkNodeProps,
  NodeRendererProps,
  PreCodeNodeProps,
} from "markstream-vue";
import { h, inject } from "vue";
import { openInNewTabKey } from "../../layout/tab-navigation";
import {
  guideNavigationKey,
  guideTargetFromHref,
} from "../../user-guide/guide";
import { isWebLink } from "./chat-links";
import "markstream-vue/index.css";

defineProps<{ content: string; final: boolean; eager?: boolean }>();

setCustomComponents("situate-chat", {
  code_block: (props: PreCodeNodeProps) => h("pre", h("code", props.node.code)),
  link: (props: LinkNodeProps) => {
    const { href, text } = props.node;
    if (guideTargetFromHref(href)) return h("a", { href }, text);
    if (isWebLink(href)) return h(LinkNode, { ...props, "aria-label": text });
    return h("span", text);
  },
});

const navigateGuide = inject(guideNavigationKey, undefined);
const openInNewTab = inject(openInNewTabKey, undefined);

function openGuideLink(event: MouseEvent) {
  const href =
    event.target instanceof Element
      ? event.target.closest("a")?.getAttribute("href")
      : null;
  if (!href) return;
  const target = guideTargetFromHref(href);
  if (!target) return;
  event.preventDefault();
  if (event.button === 1) openInNewTab?.(target);
  else if (event.button === 0) void navigateGuide?.value?.(target);
}

const configureMarkdown: NodeRendererProps["customMarkdownIt"] = (md) =>
  md.disable("image").enable("linkify").set({ linkify: true });
</script>

<template>
  <MarkdownRender
    class="chat-markdown"
    data-localization-content="external"
    mode="chat"
    custom-id="situate-chat"
    :content="content"
    :final="final"
    v-bind="
      eager
        ? {
            deferNodesUntilVisible: false,
            nodeVirtual: false,
            batchRendering: false,
            viewportPriority: false,
          }
        : {}
    "
    @click="openGuideLink"
    @auxclick="openGuideLink"
    html-policy="escape"
    :custom-markdown-it="configureMarkdown"
    :fade="false"
    :typewriter="false"
    :smooth-streaming="false"
  />
</template>

<style scoped>
.chat-markdown {
  color: inherit;
  font: inherit;
  overflow-wrap: anywhere;
}
.chat-markdown :deep(p),
.chat-markdown :deep(p .text-node) {
  white-space: normal;
}
.chat-markdown :deep(pre) {
  max-width: 100%;
  overflow-x: auto;
  padding: var(--situate-space-3);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-small);
  background: var(--situate-paper);
  white-space: pre;
}
.chat-markdown :deep(code) {
  font-family: var(--situate-font-mono, monospace);
}
.chat-markdown :deep(a) {
  color: var(--situate-link);
  text-decoration: underline;
  text-underline-offset: 3px;
}
.chat-markdown
  :deep(a:focus:where(html:not([data-input-modality="pointer"]) *)) {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
</style>
