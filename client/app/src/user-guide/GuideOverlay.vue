<script setup lang="ts">
import {
  computed,
  onBeforeUnmount,
  onErrorCaptured,
  onMounted,
  shallowRef,
  useTemplateRef,
} from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog, SituateLoading } from "@situate/ui";
import type { GuideCatalog, GuideTarget } from "./guide";

const props = defineProps<{ target: GuideTarget }>();
const emit = defineEmits<{ close: []; failure: [failure: unknown] }>();
const backLabel = computed(() =>
  t(props.target.article ? "userGuide.backToAi" : "userGuide.backToSettings"),
);
type GuideView = typeof import("./GuideView.vue").default;
const reader = useTemplateRef<InstanceType<GuideView>>("reader");
const loaded = shallowRef<{ view: GuideView; catalog: GuideCatalog }>();
const controller = new AbortController();

onMounted(async () => {
  try {
    const [view, response] = await Promise.all([
      import("./GuideView.vue"),
      fetch("/user-guide/content.json", {
        mode: "same-origin",
        signal: controller.signal,
      }),
    ]);
    if (!response.ok) throw new Error("Could not read the bundled user guide.");
    const catalog: GuideCatalog = await response.json();
    if (!catalog.articles.length)
      throw new Error("The bundled user guide is empty.");
    if (!controller.signal.aborted)
      loaded.value = { view: view.default, catalog };
  } catch (failure) {
    if (!controller.signal.aborted) emit("failure", failure);
  }
});
onBeforeUnmount(() => controller.abort());

onErrorCaptured((failure) => {
  emit("failure", failure);
  return false;
});

function cancel() {
  if (!reader.value?.back()) emit("close");
}
</script>

<template>
  <SituateDialog
    class="guide-overlay"
    appearance="plain"
    :open="true"
    :aria-label="t('userGuide.title')"
    @cancel.prevent="cancel"
  >
    <component
      :is="loaded.view"
      v-if="loaded"
      ref="reader"
      :catalog="loaded.catalog"
      :entry="props.target"
      :back-label="backLabel"
      @close="emit('close')"
    />
    <div v-else class="guide-opening">
      <SituateButton variant="plain" autofocus @click="emit('close')">{{
        backLabel
      }}</SituateButton>
      <SituateLoading
        placement="inline"
        pending
        :label="t('localization.loading')"
      />
    </div>
  </SituateDialog>
</template>

<style scoped>
.guide-overlay {
  position: fixed;
  inset: 0;
  margin: 0;
  border: 0;
  padding: 0;
  width: 100%;
  max-width: none;
  height: var(--app-viewport-height, 100%);
  max-height: none;
  overflow: hidden;
  color: var(--situate-ink);
  background: var(--situate-surface);
}
.guide-opening {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-4);
  padding: max(var(--situate-space-6), env(safe-area-inset-top))
    var(--situate-space-6);
}
</style>
