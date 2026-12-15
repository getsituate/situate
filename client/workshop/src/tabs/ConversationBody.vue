<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { SituateButton, SituateIcon, SituateIconButton } from "../ui";
import workspaceContextCopy from "../localization/en.workspace-context.json" with { type: "json" };
import type { WorkspaceDocument } from "../settings/model";
import ChatWelcome from "../chat/ChatWelcome.vue";
import ChatModeSurface from "../chat/ChatModeSurface.vue";
import ChatTranscript from "../chat/ChatTranscript.vue";
import type { Event } from "../chat/model";
import ChatModelChoice from "../chat/ChatModelChoice.vue";
import NavigationComposer from "../navigation/NavigationComposer.vue";
import { chatGuard } from "../ai/model";
import copy from "../localization/en.tabs.json";
import type { Conversation, TabsAction } from "./model";
const props = defineProps<{
  conversation: Conversation;
  active: boolean;
  focusOnMount?: boolean;
}>();
const emit = defineEmits<{
  action: [action: TabsAction];
  openWorkspaceDocument: [document: WorkspaceDocument];
}>();
const referenceName = computed(() => {
  const document = props.conversation.workspaceReference;
  return document ? workspaceContextCopy.documents[document].title : "";
});
function removeReference() {
  emit("action", {
    type: "remove-workspace-reference",
    id: props.conversation.id,
  });
  void nextTick(focus);
}
const empty = computed(
  () =>
    !props.conversation.messages.length &&
    props.conversation.activity === "ready",
);
const guard = computed(() => chatGuard(props.conversation.ai));
const events = computed(() =>
  props.conversation.messages.flatMap((text, index): Event[] => {
    const reply = props.conversation.replies?.[index];
    const turn: Event[] = [
      { kind: "message", id: `message-${index}`, speaker: "user", text },
    ];
    if (reply)
      turn.push({
        kind: "message",
        id: `reply-${index}`,
        speaker: "assistant",
        text: reply,
      });
    return turn;
  }),
);
const replyEnd = ref<HTMLElement>();
watch(replyEnd, (target, _, cleanup) => {
  if (!target || typeof IntersectionObserver === "undefined") return;
  const { id, messages } = props.conversation;
  const index = messages.length - 1;
  let visible = false;
  function read() {
    if (
      visible &&
      !document.hidden &&
      document.hasFocus() &&
      !document.querySelector(":modal")
    ) {
      emit("action", { type: "read-reply", id, index });
    }
  }
  const observer = new IntersectionObserver(([entry]) => {
    visible = !!entry?.isIntersecting;
    read();
  });
  observer.observe(target);
  window.addEventListener("focus", read);
  document.addEventListener("visibilitychange", read);
  document.addEventListener("close", read, true);
  cleanup(() => {
    observer.disconnect();
    window.removeEventListener("focus", read);
    document.removeEventListener("visibilitychange", read);
    document.removeEventListener("close", read, true);
  });
});
const composer = ref<InstanceType<typeof NavigationComposer>>();
const welcome = ref<InstanceType<typeof ChatWelcome>>();
function focus() {
  if (empty.value) welcome.value?.focus();
  else composer.value?.focus();
}
watch(empty, () => nextTick(focus));
onMounted(() => {
  if (props.active && props.focusOnMount) focus();
});
</script>

<template>
  <section class="chat-screen" :aria-label="conversation.title">
    <ChatModeSurface
      :title="conversation.title"
      :session-key="`tabs:${conversation.id}`"
      :draft="conversation.draft"
      :working="conversation.activity === 'working'"
      :empty="empty"
      :events="events"
      content-selector=".chat-thread, .welcome"
      @draft="
        emit('action', { type: 'draft', id: conversation.id, value: $event })
      "
    >
      <template #default="{ developmentEvents }">
        <ChatWelcome
          v-if="empty && !developmentEvents.length"
          ref="welcome"
          :active="active"
          :draft="conversation.draft"
          :greeting="conversation.greeting"
          :ai="conversation.ai"
          :thinking="conversation.thinking"
          :send-enabled="!guard"
          :send-unavailable-reason="guard || copy.replyPlaceholder"
          @draft="
            emit('action', {
              type: 'draft',
              id: conversation.id,
              value: $event,
            })
          "
          @ai="
            emit('action', {
              type: 'conversation-ai',
              id: conversation.id,
              value: $event,
            })
          "
          @thinking="
            emit('action', {
              type: 'conversation-thinking',
              id: conversation.id,
              value: $event,
            })
          "
          @send="emit('action', { type: 'send', id: conversation.id })"
        >
          <template v-if="$slots.greeting" #greeting
            ><slot name="greeting"
          /></template>
          <template v-if="conversation.workspaceReference" #attachments>
            <div class="workspace-reference">
              <SituateButton
                class="workspace-reference-link"
                variant="plain"
                :aria-label="
                  workspaceContextCopy.openReference.replace(
                    '{document}',
                    referenceName,
                  )
                "
                @click="
                  emit(
                    'openWorkspaceDocument',
                    conversation.workspaceReference!,
                  )
                "
              >
                <SituateIcon name="notes" />
                {{ referenceName }}
              </SituateButton>
              <SituateIconButton
                icon="close"
                :label="
                  workspaceContextCopy.removeReference.replace(
                    '{document}',
                    referenceName,
                  )
                "
                @click="removeReference"
              />
            </div>
          </template>
        </ChatWelcome>
        <template v-else>
          <div
            class="chat-scroll"
            role="region"
            tabindex="0"
            :aria-label="copy.conversationHistory"
          >
            <div class="chat-thread">
              <template v-if="conversation.replies">
                <ChatTranscript :events="events" />
                <div
                  v-if="conversation.unread"
                  ref="replyEnd"
                  class="reply-end"
                />
              </template>
              <template v-else>
                <article
                  v-for="(message, index) in conversation.messages"
                  :key="index"
                  class="chat-message user sent-message"
                >
                  <span class="speaker">{{ copy.chatYou }}</span>
                  <p>{{ message }}</p>
                </article>
              </template>
              <ChatTranscript
                v-if="developmentEvents.length"
                :events="developmentEvents"
              />
              <p
                v-if="conversation.activity === 'working'"
                class="work-status"
                role="status"
              >
                {{ copy.working }}
              </p>
            </div>
          </div>
          <footer class="chat-footer">
            <div class="composer-area">
              <NavigationComposer
                ref="composer"
                :working="conversation.activity === 'working'"
                :model-value="conversation.draft"
                :send-enabled="!guard"
                :send-unavailable-reason="guard || copy.replyPlaceholder"
                @update:model-value="
                  emit('action', {
                    type: 'draft',
                    id: conversation.id,
                    value: $event,
                  })
                "
                @send="emit('action', { type: 'send', id: conversation.id })"
                @stop="
                  emit('action', {
                    type: 'activity',
                    id: conversation.id,
                    value: 'ready',
                  })
                "
              />
              <ChatModelChoice
                :active="active"
                :state="conversation.ai"
                :thinking="conversation.thinking"
                @update:state="
                  emit('action', {
                    type: 'conversation-ai',
                    id: conversation.id,
                    value: $event,
                  })
                "
                @thinking="
                  emit('action', {
                    type: 'conversation-thinking',
                    id: conversation.id,
                    value: $event,
                  })
                "
                @focus-draft="composer?.focus()"
              />
            </div>
          </footer>
        </template>
      </template>
    </ChatModeSurface>
  </section>
</template>

<style scoped src="../chat/chat.css"></style>
<style scoped>
.reply-end {
  height: 1px;
}
.workspace-reference {
  display: inline-flex;
  align-items: stretch;
  max-width: 100%;
  margin: var(--situate-space-2) var(--situate-space-2) 0;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
}
.workspace-reference-link {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-width: 0;
  padding-inline: var(--situate-space-2);
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: var(--situate-text-caption);
  font-weight: 600;
}
.workspace-reference-link:hover {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
</style>
