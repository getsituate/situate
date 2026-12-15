<script setup lang="ts">
import { isIosProviderWorkspace } from "../workspaces/api";
import {
  inject,
  nextTick,
  onBeforeUnmount,
  ref,
  shallowRef,
  useId,
  watch,
} from "vue";
import { localizeError, t } from "@situate/localization";
import { SituateButton, SituateLoading } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import FileEditor from "../files/FileEditor.vue";
import RenderedFile from "../files/RenderedFile.vue";
import "../files/files.css";
import type { FileDocument } from "../files/api";
import { loadWorkspace, request, workspaceSession } from "../files/sessions";
import type { FilePaneNavigation } from "../files/presentation";
import { paneVisibility } from "../layout/pane-visibility";
import type { ViewTarget } from "../layout/navigation";
import {
  readWorkspaceDocument,
  resolveWorkspaceContextPath,
  workingMethodPath,
  workspaceDocuments,
  workspaceDocumentTitle,
  type WorkspaceContextChat,
  type WorkspaceDocument,
} from "../settings/workspace-context";

const props = defineProps<{
  scope: string;
  focusDocument?: WorkspaceDocument;
  startChat?: (request: WorkspaceContextChat) => Promise<void>;
}>();
const emit = defineEmits<{ navigate: [target: ViewTarget] }>();
const id = useId();
const visibility = inject(paneVisibility, undefined);
const session = workspaceSession(props.scope);
const paths: Record<WorkspaceDocument, string> = {
  about: "",
  method: workingMethodPath,
};
const documents = shallowRef<
  Partial<Record<WorkspaceDocument, FileDocument | null>>
>({});
const loading = ref(false);
const openingEdit = ref(false);
const starting = ref(false);
const error = shallowRef<unknown>();
const loadFailed = ref(false);
const edit = shallowRef<{ kind: WorkspaceDocument; path: string }>();
const editorRevision = ref(0);
const editPresentation = { mode: "source", treeOpen: false } as const;
let live = true;
let loadSequence = 0;
onBeforeUnmount(() => {
  live = false;
});
async function load() {
  const pending = ++loadSequence;
  loading.value = true;
  try {
    paths.about ||= isIosProviderWorkspace(props.scope)
      ? (session.aboutPath ?? "")
      : await resolveWorkspaceContextPath(props.scope);
    if (!live || pending !== loadSequence) return;
    if (paths.about) session.aboutPath = paths.about;
    await loadWorkspace(session);
    if (session.error) throw session.error;
    const [about, method] = await Promise.all([
      paths.about ? readWorkspaceDocument(session, paths.about) : null,
      readWorkspaceDocument(session, paths.method),
    ]);
    if (!live || pending !== loadSequence) return;
    const firstLoad = documents.value.method === undefined;
    documents.value = { about, method };
    loadFailed.value = false;
    if (firstLoad && props.focusDocument)
      void nextTick(() => focusDocumentHeading(props.focusDocument));
  } catch (reason) {
    if (live && pending === loadSequence) {
      loadFailed.value = true;
      error.value = reason;
    }
  } finally {
    if (live && pending === loadSequence) loading.value = false;
  }
}
watch(
  () => visibility?.value ?? true,
  (visible) => {
    if (visible) void load();
  },
  { immediate: true },
);
function focusDocumentHeading(kind: WorkspaceDocument | undefined) {
  if (kind)
    document.getElementById(`${id}-${kind}`)?.focus({ preventScroll: true });
}
watch(
  () => props.focusDocument,
  (kind) => void nextTick(() => focusDocumentHeading(kind)),
  { immediate: true },
);
function canEditSource(kind: WorkspaceDocument) {
  return !!documents.value[kind] || !!session.files[paths[kind]]?.dirty;
}
async function beginEdit(kind: WorkspaceDocument) {
  if (loading.value || starting.value || openingEdit.value || edit.value)
    return;
  openingEdit.value = true;
  const current = () => live && (visibility?.value ?? true);
  try {
    if (!session.snapshot?.writable)
      throw new Error(
        session.snapshot?.reason ?? "native.files.provider.readOnly",
      );
    if (kind === "about" && !paths.about) {
      paths.about = await resolveWorkspaceContextPath(props.scope);
      if (!current()) return;
      session.aboutPath = paths.about;
    }
    const path = paths[kind];
    if (!canEditSource(kind)) {
      await loadWorkspace(session);
      if (!current()) return;
      if (session.error) throw session.error;
      if (
        !canEditSource(kind) &&
        !session.snapshot?.entries.some((entry) => entry.path === path)
      ) {
        const created = await request(
          session,
          { operation: "create", path, text: "" },
          current,
        );
        if (created.status !== "saved")
          throw new Error(created.message ?? "firstSteps.contextSaveFailed");
      }
    }
    if (current()) edit.value = { kind, path };
  } catch (reason) {
    if (live) error.value = reason;
  } finally {
    openingEdit.value = false;
  }
}
async function closeEdit() {
  const kind = edit.value?.kind;
  edit.value = undefined;
  await load();
  await nextTick();
  if (live && !edit.value) focusDocumentHeading(kind);
}
function navigateFromEditor(target: FilePaneNavigation) {
  if (!target.revision && target.contentId === edit.value?.path) {
    editorRevision.value++;
    return;
  }
  emit("navigate", target);
}
async function chat(kind: WorkspaceDocument) {
  if (
    !props.startChat ||
    starting.value ||
    loading.value ||
    openingEdit.value ||
    documents.value[kind] === undefined
  )
    return;
  starting.value = true;
  try {
    const document = documents.value[kind];
    const expectedRevision = document?.version.text.trim()
      ? document.version.revision
      : undefined;
    await props.startChat({ document: kind, expectedRevision });
  } catch (reason) {
    if (live) error.value = reason;
  } finally {
    starting.value = false;
  }
}
function empty(kind: WorkspaceDocument) {
  return t(
    kind === "about"
      ? "workspaceContext.aboutEmpty"
      : "workspaceContext.methodEmpty",
  );
}
function navigate(path: string) {
  emit("navigate", { kind: "view", viewId: "files", contentId: path });
}
</script>

<template>
  <div v-if="edit" class="workspace-document-editor">
    <FileEditor
      :key="editorRevision"
      embedded
      :workspace-id="scope"
      :workspace-name="''"
      :target="{ contentId: edit.path }"
      :presentation="editPresentation"
      :document-only="{ title: workspaceDocumentTitle(edit.kind) }"
      @leave="closeEdit"
      @navigate="navigateFromEditor"
    />
  </div>
  <div
    v-else
    class="workspace-documents"
    :aria-busy="loading || starting || openingEdit"
  >
    <SituateLoading
      v-if="loading && documents.method === undefined"
      :pending="loading"
      :label="t('firstSteps.contextTitle')"
    />
    <section
      v-else-if="loadFailed && documents.method === undefined"
      class="workspace-context-unavailable"
      role="region"
      :aria-label="t('workspaceContext.openFailed')"
    >
      <p>{{ t("workspaceContext.openFailed") }}</p>
      <SituateButton @click="load">{{ t("layoutHost.retry") }}</SituateButton>
    </section>
    <template v-else>
      <section
        v-for="kind in workspaceDocuments"
        :key="kind"
        :aria-labelledby="`${id}-${kind}`"
      >
        <div :data-working-method-document="kind === 'method' ? '' : undefined">
          <header class="workspace-document-header">
            <h3 :id="`${id}-${kind}`" tabindex="-1">
              {{ workspaceDocumentTitle(kind) }}
            </h3>
            <div class="workspace-document-actions">
              <SituateButton
                variant="plain"
                class="workspace-document-edit"
                :aria-label="
                  t(
                    canEditSource(kind)
                      ? 'workspaceContext.editDocument'
                      : 'workspaceContext.createDocument',
                    {
                      document: workspaceDocumentTitle(kind),
                    },
                  )
                "
                :disabled="loading || openingEdit"
                @click="beginEdit(kind)"
                >{{
                  t(
                    canEditSource(kind)
                      ? "files.editSource"
                      : "workspaceContext.create",
                  )
                }}</SituateButton
              >
              <SituateButton
                v-if="startChat"
                variant="secondary"
                :disabled="starting"
                :aria-label="
                  t(
                    documents[kind]?.version.text.trim()
                      ? 'workspaceContext.editDocumentInChat'
                      : 'workspaceContext.writeDocumentInChat',
                    { document: workspaceDocumentTitle(kind) },
                  )
                "
                @click="chat(kind)"
                >{{
                  t(
                    documents[kind]?.version.text.trim()
                      ? "workspaceContext.editInChat"
                      : "workspaceContext.writeInChat",
                  )
                }}</SituateButton
              >
            </div>
          </header>
          <div
            v-if="documents[kind]?.version.text.trim()"
            class="workspace-document-body"
          >
            <RenderedFile
              :session="session"
              :path="paths[kind]"
              :text="documents[kind]!.version.text"
              :document="documents[kind]!"
              @navigate="navigate"
            />
          </div>
          <p v-else class="workspace-document-empty">{{ empty(kind) }}</p>
        </div>
      </section>
    </template>
  </div>
  <ErrorDialog
    :open="!!error"
    :message="localizeError(error)"
    @dismiss="error = undefined"
  />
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
.workspace-document-header,
.workspace-document-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
}
.workspace-document-header {
  justify-content: space-between;
}
.workspace-document-edit {
  min-height: 44px;
  padding-inline: var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  color: var(--situate-ink);
  font: inherit;
  font-size: var(--situate-text-caption);
}
.workspace-document-edit:hover {
  background: var(--situate-paper);
}
.workspace-document-body :deep(.markdown) {
  padding: 0;
  margin: 0;
  max-width: none;
}
.workspace-document-empty {
  color: var(--situate-muted);
}
.workspace-document-editor {
  height: clamp(18rem, 55dvh, 36rem);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  overflow: hidden;
}
.workspace-document-editor :deep(.source-text) {
  min-height: 12rem;
}
</style>
