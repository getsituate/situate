<script setup lang="ts">
import { computed, onBeforeUnmount, ref, useId } from "vue";
import { t } from "@situate/localization";
import {
  SituateButton,
  SituateDialogActions,
  SituateInput,
  SituateLoading,
  SituateTextarea,
} from "@situate/ui";
import FileDialog from "./FileDialog.vue";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { filesRequest, localizeFileError, type ReceivedDraft } from "./api";
import { newMarkdownPath } from "./paths";

const props = defineProps<{ workspaceId: string; writable: boolean }>();
const emit = defineEmits<{ saved: [path: string] }>();
const inputId = useId();
const open = ref(false);
const busy = ref(false);
const drafts = ref<ReceivedDraft[]>();
const selected = ref<ReceivedDraft>();
const destination = ref("");
const error = ref<unknown>();
let alive = true;
onBeforeUnmount(() => {
  alive = false;
});

const readable = computed(() => drafts.value?.length === 0);

async function review() {
  open.value = true;
  busy.value = true;
  drafts.value = undefined;
  selected.value = undefined;
  destination.value = "";
  try {
    const reply = await filesRequest({
      operation: "receivedDrafts",
      workspaceId: props.workspaceId,
    });
    if (alive) drafts.value = reply.receivedDrafts;
  } catch (failure) {
    if (alive) error.value = failure;
  } finally {
    if (alive) busy.value = false;
  }
}

async function saveCopy() {
  const draft = selected.value;
  const path = newMarkdownPath(destination.value.trim());
  if (!draft || !path || busy.value || !props.writable) return;
  busy.value = true;
  try {
    const reply = await filesRequest({
      operation: "recoverDraftCopy",
      workspaceId: props.workspaceId,
      path: draft.path,
      expectedRevision: draft.revision,
      destination: path,
    });
    if (reply.status !== "saved")
      throw reply.message ?? "files.thisActionDidNotComplete";
    if (!alive) return;
    open.value = false;
    emit("saved", reply.document.path);
  } catch (failure) {
    if (alive) error.value = failure;
  } finally {
    if (alive) busy.value = false;
  }
}
</script>

<template>
  <div class="file-notice">
    <SituateButton
      variant="secondary"
      size="small"
      type="button"
      @click="review"
    >
      {{ t("files.receivedDrafts") }}
    </SituateButton>
  </div>
  <FileDialog
    v-if="open"
    :title="t('files.receivedDrafts')"
    :busy="busy"
    @dismiss="open = false"
  >
    <div class="dialog-body">
      <SituateLoading
        v-if="busy && !drafts"
        placement="inline"
        pending
        :label="t('files.loadingFiles')"
      />
      <p v-else-if="readable">{{ t("files.noReceivedDrafts") }}</p>
      <template v-else>
        <p>{{ t("files.receivedDraftCopyInfo") }}</p>
        <div v-for="draft in drafts" :key="draft.path">
          <SituateButton
            type="button"
            variant="secondary"
            :aria-pressed="selected === draft"
            :disabled="busy"
            @click="
              selected = draft;
              destination = '';
            "
          >
            <span data-localization-content="user">{{ draft.path }}</span>
          </SituateButton>
        </div>
        <form v-if="selected" @submit.prevent="saveCopy">
          <SituateTextarea
            readonly
            :aria-label="t('files.receivedDraftText')"
            :value="selected.text"
          />
          <label :for="inputId">{{ t("files.receivedDraftCopyPath") }}</label>
          <SituateInput
            :id="inputId"
            v-model="destination"
            :disabled="busy"
            required
          />
          <SituateDialogActions>
            <SituateButton
              variant="primary"
              type="submit"
              :busy="busy"
              :disabled="!writable"
            >
              {{ t("files.saveReceivedDraftCopy") }}
            </SituateButton>
          </SituateDialogActions>
        </form>
      </template>
    </div>
  </FileDialog>
  <ErrorDialog
    :open="error !== undefined"
    :message="localizeFileError(error)"
    @dismiss="error = undefined"
  />
</template>
