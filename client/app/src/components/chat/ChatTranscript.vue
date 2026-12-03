<script setup lang="ts">
import type { ActionIssue } from "../../ai/chat-recovery";
import type { ActiveWorkBlock, WorkBlock } from "../../ai/work-blocks";
import { computed } from "vue";
import { t } from "@situate/localization";
import type { AgentMessage } from "../../ai/contracts";
import type { PluginNotice } from "../../ai/plugin-notices";
import type { RetainedQuestion } from "../../ai/question";
import type { ToolActivity } from "./transcript";
import type { ContentReference } from "../../files/content-reference";
import { conversationHistory } from "./work-history";
import TranscriptEntries from "./TranscriptEntries.vue";
import ChatWorkHistory from "./ChatWorkHistory.vue";
import ChatSystemAnnouncement from "./ChatSystemAnnouncement.vue";
const props = defineProps<{
  messages: AgentMessage[];
  messageOffset?: number;
  workBlocks?: WorkBlock[];
  activeWork?: ActiveWorkBlock;
  workError?: unknown;
  resumableRun?: string;
  activity: ToolActivity[];
  running: boolean;
  scope: string;
  openReference?: (reference: ContentReference, inNewTab?: boolean) => void;
  notices?: PluginNotice[];
  questions?: RetainedQuestion[];
  announcement?: PluginNotice;
}>();
const emit = defineEmits<{
  preview: [preview: NonNullable<RetainedQuestion["preview"]>];
  investigate: [issue: ActionIssue, workKey: string];
  resume: [runId: string];
}>();
const latestIssue = computed(() => {
  const work = props.workBlocks?.at(-1);
  return !props.running && work?.issues?.length ? work : undefined;
});
const blocks = computed(() =>
  conversationHistory(
    props.messages,
    props.activity,
    props.running,
    props.notices,
    props.questions,
    props.workBlocks,
    props.activeWork,
    props.workError,
    props.messageOffset,
  ),
);
</script>
<template>
  <div
    v-if="blocks.length"
    class="messages"
    :aria-label="t('navigation.conversation')"
  >
    <template v-for="block in blocks" :key="block.key">
      <ChatWorkHistory
        v-if="block.kind === 'history'"
        :period="block"
        :resumable-run="resumableRun"
        :scope="scope"
        @investigate="emit('investigate', $event, block.key)"
        @resume="emit('resume', $event)"
        :open-reference="openReference"
        @preview="emit('preview', $event)"
      />
      <TranscriptEntries
        v-else
        :entries="[block]"
        :scope="scope"
        :open-reference="openReference"
        @preview="emit('preview', $event)"
      />
    </template>
  </div>
  <ChatSystemAnnouncement
    :id="announcement?.id"
    :message="
      announcement
        ? t('chat.pluginAvailable', { pluginName: announcement.pluginName })
        : ''
    "
  />
  <ChatSystemAnnouncement
    :id="latestIssue?.id"
    :message="t('chat.recoveryAnnouncement')"
  />
</template>
<style scoped>
.messages {
  --chat-block-gap: 20px;
  display: flex;
  flex-direction: column;
  gap: var(--chat-block-gap);
  min-width: 0;
}
.messages > :deep(.duration) {
  margin-block-start: calc(8px - var(--chat-block-gap));
}
</style>
