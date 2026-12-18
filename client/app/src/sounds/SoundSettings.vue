<script setup lang="ts">
import { computed, ref, useId } from "vue";
import { t } from "@situate/localization";
import { SituateIconButton, SituateSwitch } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { dictation } from "../dictation/runtime";
import {
  previewSound,
  setSoundSetting,
  soundSettings,
  type Sound,
  type SoundSetting,
} from "./runtime";

const id = useId();
const error = ref("");
const labels = computed(() => ({
  backgroundOnly: t("sounds.backgroundOnly"),
  reply: t("sounds.reply"),
  question: t("sounds.question"),
  error: t("sounds.error"),
  plugin: t("sounds.plugin"),
  start: t("sounds.start"),
  stop: t("sounds.stop"),
  interrupted: t("sounds.interrupted"),
}));
const groups = computed(() => [
  {
    title: t("sounds.chat"),
    settings: [
      "backgroundOnly",
      "reply",
      "question",
      "error",
      "plugin",
    ] as const,
  },
  ...(dictation.supported
    ? [
        {
          title: t("dictation.title"),
          settings: ["start", "stop", "interrupted"] as const,
        },
      ]
    : []),
]);

function change(key: SoundSetting, event: Event) {
  const input = event.currentTarget as HTMLInputElement;
  try {
    setSoundSetting(key, input.checked);
  } catch {
    input.checked = soundSettings[key];
    error.value = t("sounds.saveFailed");
  }
}

async function preview(sound: Sound) {
  if ((await previewSound(sound)) === false)
    error.value = t("sounds.playFailed");
}
</script>

<template>
  <label class="sound-row master" :for="`${id}-sound-enabled`">
    {{ t("sounds.enabled") }}
    <SituateSwitch
      :id="`${id}-sound-enabled`"
      :checked="soundSettings.enabled"
      @change="change('enabled', $event)"
    />
  </label>
  <section
    v-for="group in groups"
    :key="group.settings[0]"
    class="settings-group"
    :aria-labelledby="`${id}-${group.settings[0]}`"
  >
    <h3 :id="`${id}-${group.settings[0]}`">{{ group.title }}</h3>
    <div v-for="key in group.settings" :key="key" class="sound-row">
      <label :for="`${id}-sound-${key}`">{{ labels[key] }}</label>
      <SituateIconButton
        v-if="key !== 'backgroundOnly'"
        :label="t('sounds.preview', { sound: labels[key] })"
        :disabled="!soundSettings.enabled || dictation.busy"
        @click="preview(key)"
      >
        <svg
          aria-hidden="true"
          width="20"
          height="20"
          viewBox="0 0 20 20"
          fill="currentColor"
        >
          <circle
            cx="10"
            cy="10"
            r="8.5"
            stroke="currentColor"
            stroke-width="1.5"
            fill="none"
          />
          <path d="M8 6.5v7L14 10z" />
        </svg>
      </SituateIconButton>
      <SituateSwitch
        :id="`${id}-sound-${key}`"
        :checked="soundSettings[key]"
        :disabled="!soundSettings.enabled"
        @change="change(key, $event)"
      />
    </div>
  </section>
  <ErrorDialog :open="!!error" :message="error" @dismiss="error = ''" />
</template>

<style scoped>
.sound-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-3);
  min-height: 52px;
  font-size: var(--situate-text-small);
}
.sound-row + .sound-row {
  border-top: 1px solid var(--situate-line);
}
.sound-row label {
  flex: 1;
  overflow-wrap: anywhere;
}
.master {
  margin-bottom: var(--situate-space-6);
  font-size: var(--situate-text-body);
  font-weight: 650;
}
</style>
