<script setup lang="ts">
import type { Call } from "./model";
import { historyCopy } from "./work-history";

withDefaults(defineProps<{ call: Call; locale?: "en" | "de" }>(), {
  locale: "en",
});
</script>

<template>
  <div class="history-call-data">
    <section v-if="call.result || call.resultImage" class="call-result">
      <h3>{{ historyCopy[locale].result }}</h3>
      <img
        v-if="call.resultImage"
        class="call-image"
        :src="call.resultImage.src"
        :alt="call.resultImage.alt"
      />
      <p v-if="call.result && call.resultFormat === 'prose'" class="call-prose">
        {{ call.result }}
      </p>
      <pre v-else-if="call.result">{{ call.result }}</pre>
    </section>
    <div class="call-input">
      <div class="call-input-heading">
        <h3 v-if="call.input">{{ historyCopy[locale].input }}</h3>
        <code class="history-tool-name">{{ call.tool }}</code>
      </div>
      <pre v-if="call.input">{{ call.input }}</pre>
    </div>
  </div>
</template>

<style scoped>
.history-call-data {
  padding: var(--situate-space-4);
  color: var(--situate-ink);
  overflow-wrap: anywhere;
}
.history-call-data h3 {
  margin: 0;
  color: var(--situate-muted);
  font-size: 0.75rem;
  font-weight: var(--situate-weight-heading);
}
.call-result + .call-input {
  margin-block-start: var(--situate-space-3);
  padding-block-start: var(--situate-space-3);
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.call-input-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--situate-space-1) var(--situate-space-2);
}
.history-tool-name {
  color: var(--situate-muted);
  font: 0.75rem var(--situate-font-mono);
}
.history-call-data pre,
.call-prose {
  margin: var(--situate-space-1) 0 0;
  white-space: pre-wrap;
}
.history-call-data pre {
  font: var(--situate-text-caption) / 1.6 var(--situate-font-mono);
}
.call-input pre {
  color: var(--situate-muted);
}
.call-prose {
  max-inline-size: var(--situate-measure);
  font-size: var(--situate-text-small);
  line-height: var(--situate-leading-body);
}
.call-image {
  display: block;
  inline-size: min(100%, 13rem);
  block-size: auto;
  margin-block: var(--situate-space-2);
  border-radius: var(--situate-radius-small);
}
@container (max-width: 420px) {
  .history-call-data {
    padding: var(--situate-space-3);
  }
}
</style>
