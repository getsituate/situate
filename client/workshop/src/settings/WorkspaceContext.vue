<script setup lang="ts">
import { ref, useId } from "vue";
import { SituateButton, SituateTextarea } from "../ui";
import MarkdownContent from "../editor/MarkdownContent.vue";
import EditorDialog from "../editor/EditorDialog.vue";
import copy from "../localization/en.workspace-context.json" with { type: "json" };
import type { WorkspaceDocument } from "./model";

const props = defineProps<{ documents: Record<WorkspaceDocument, string> }>();
const emit = defineEmits<{
  save: [document: WorkspaceDocument, text: string];
  chat: [document: WorkspaceDocument];
}>();
const documentKinds: readonly WorkspaceDocument[] = ["about", "method"];
const editing = ref<WorkspaceDocument>();
const source = ref("");
const id = useId();
function edit(document: WorkspaceDocument, event: MouseEvent) {
  if (event.currentTarget instanceof HTMLElement) event.currentTarget.focus();
  source.value = props.documents[document];
  editing.value = document;
}
function save() {
  if (!editing.value) return;
  emit("save", editing.value, source.value.trim() ? source.value : "");
  editing.value = undefined;
}
defineExpose({
  focusDocument: (document: WorkspaceDocument) =>
    window.document.getElementById(`${id}-${document}`)?.focus(),
});
</script>

<template>
  <div class="workspace-documents">
    <section
      v-for="document in documentKinds"
      :key="document"
      :aria-labelledby="`${id}-${document}`"
    >
      <header class="document-header">
        <h3 :id="`${id}-${document}`" tabindex="-1">
          {{ copy.documents[document].title }}
        </h3>
        <div class="document-actions">
          <SituateButton
            variant="plain"
            :aria-label="
              copy.editDocument.replace(
                '{document}',
                copy.documents[document].title,
              )
            "
            @click="edit(document, $event)"
            >{{ copy.edit }}</SituateButton
          >
          <SituateButton
            variant="secondary"
            :aria-label="
              (props.documents[document].trim()
                ? copy.editDocumentInChat
                : copy.writeDocumentInChat
              ).replace('{document}', copy.documents[document].title)
            "
            @click="emit('chat', document)"
            >{{
              props.documents[document].trim()
                ? copy.editInChat
                : copy.writeInChat
            }}</SituateButton
          >
        </div>
      </header>
      <MarkdownContent
        v-if="props.documents[document].trim()"
        class="document-body"
        :content="props.documents[document]"
        readonly
        readonly-description=""
      />
      <p v-else class="document-empty">{{ copy.documents[document].empty }}</p>
    </section>
  </div>
  <EditorDialog
    v-if="editing"
    :title="
      copy.editDocument.replace('{document}', copy.documents[editing].title)
    "
    keep-open-on-backdrop
    @close="editing = undefined"
  >
    <form class="document-form" @submit.prevent="save">
      <SituateTextarea
        :model-value="source"
        :aria-label="copy.documents[editing].title"
        rows="8"
        @update:model-value="source = String($event)"
      />
      <div class="document-actions">
        <SituateButton
          variant="secondary"
          type="button"
          @click="editing = undefined"
          >{{ copy.cancel }}</SituateButton
        >
        <SituateButton type="submit">{{ copy.save }}</SituateButton>
      </div>
    </form>
  </EditorDialog>
</template>

<style scoped>
.workspace-documents {
  display: grid;
  gap: var(--situate-space-6);
}
.workspace-documents section + section {
  border-block-start: 1px solid var(--situate-line);
  padding-block-start: var(--situate-space-4);
}
.document-header,
.document-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
}
.document-header {
  justify-content: space-between;
}
.document-header h3 {
  margin: 0;
  font-size: 1rem;
}
.document-body {
  padding: 0;
  margin: 0;
  max-width: none;
}
.document-empty {
  color: var(--situate-muted);
}
.document-form {
  display: grid;
  gap: var(--situate-space-4);
}
.document-form textarea {
  width: 100%;
  font-family: var(--situate-font-mono);
}
.document-form .document-actions {
  justify-content: flex-end;
}
</style>
