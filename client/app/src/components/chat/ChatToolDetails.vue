<script setup lang="ts">
import { t, isMessageKey, localizeError } from "@situate/localization";
import { computed } from "vue";
import { gmailRequestError } from "../../plugins/gmail-errors";
import ChatImage from "./ChatImage.vue";
import { pretty, type ToolView } from "./transcript";
const props = defineProps<{ call: ToolView; scope: string }>();
function presentText(text: string) {
  if (
    props.call.result?.isError &&
    (isMessageKey(text) || gmailRequestError(text))
  )
    return { text: localizeError(text), structured: false };
  const first = text.trimStart()[0];
  if (first === "[" || first === "{") {
    try {
      const value: unknown = JSON.parse(text);
      // A round trip can lose numeric precision, duplicate keys or escape spelling.
      return {
        text: JSON.stringify(value) === text.trim() ? pretty(value) : text,
        structured: true,
      };
    } catch {
      return { text, structured: false };
    }
  }
  const args = props.call.args;
  const structured =
    props.call.name === "read_plugin_development" &&
    typeof args === "object" &&
    args !== null &&
    "resource" in args &&
    args.resource === "document-source-contract";
  return { text, structured };
}
const result = computed(() =>
  props.call.result?.content.map((block) =>
    block.type === "text" ? { ...block, ...presentText(block.text) } : block,
  ),
);
</script>

<template>
  <div class="tool-content">
    <section v-if="result?.length" class="tool-output">
      <h4>{{ t("chat.result") }}</h4>
      <template v-for="(block, index) in result" :key="index">
        <component
          :is="block.structured ? 'pre' : 'p'"
          v-if="block.type === 'text'"
          class="tool-result-text"
          data-localization-content="user"
          >{{ block.text }}</component
        >
        <ChatImage v-else :scope="scope" :image="block" />
      </template>
    </section>
    <section
      v-else-if="!call.result && call.progress !== undefined"
      class="tool-output"
    >
      <h4>{{ t("chat.progress") }}</h4>
      <pre data-localization-content="user">{{ pretty(call.progress) }}</pre>
    </section>
    <div class="tool-input">
      <div class="tool-input-heading">
        <h4 v-if="call.args !== undefined">{{ t("chat.input") }}</h4>
        <code class="tool-identifier" data-localization-content="identity">{{
          call.name
        }}</code>
      </div>
      <pre v-if="call.args !== undefined" data-localization-content="user">{{
        pretty(call.args)
      }}</pre>
    </div>
  </div>
</template>

<style scoped>
.tool-content {
  padding: var(--situate-space-4);
  color: var(--situate-ink);
  overflow-wrap: anywhere;
}
.tool-output + .tool-input {
  margin-block-start: var(--situate-space-3);
  padding-block-start: var(--situate-space-3);
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.tool-input-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--situate-space-1) var(--situate-space-2);
}
h4 {
  margin: 0;
  color: var(--situate-muted);
  font-size: var(--situate-text-label);
  font-weight: var(--situate-weight-heading);
}
.tool-identifier {
  font: var(--situate-text-label) var(--situate-font-mono);
}
.tool-input {
  color: var(--situate-muted);
}
pre,
.tool-result-text {
  margin: var(--situate-space-1) 0 0;
  white-space: pre-wrap;
}
pre {
  font: var(--situate-text-caption) / 1.6 var(--situate-font-mono);
}
p.tool-result-text {
  max-inline-size: var(--situate-measure);
  font-size: var(--situate-text-small);
  line-height: var(--situate-leading-body);
}
@container (max-width: 420px) {
  .tool-content {
    padding: var(--situate-space-3);
  }
}
</style>
