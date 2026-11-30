<script setup lang="ts">
import {
  computed,
  nextTick,
  onMounted,
  ref,
  shallowRef,
  useId,
  useTemplateRef,
} from "vue";
import { invoke } from "@tauri-apps/api/core";
import { localizeError, t } from "@situate/localization";
import { SituateButton, SituateDialog, SituateSwitch } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import type { PluginRuntime } from "../plugins/runtime";
import "./settings.css";

const props = defineProps<{
  workspaceScope?: string;
  connection: "gmail" | "google";
  plugins?: Promise<PluginRuntime | undefined>;
  onMigrateGmail?: (assignment: string) => Promise<void>;
}>();
const google = props.connection === "google";
const experimentCommand = `${props.connection}_experiment`;
const installCommand = `${props.connection}_install`;
const enabled = ref<boolean>();
const installing = ref(false);
const installed = ref(false);
const updateAvailable = ref(false);
const pending = ref(false);
const migrating = ref(false);
const runtime = shallowRef<PluginRuntime>();
const gmailDependents = computed(() => {
  if (runtime.value?.state.status !== "ready") return;
  const { plugins } = runtime.value.state;
  if (!plugins.some((plugin) => plugin.id === "situate-gmail")) return;
  return plugins
    .filter(
      (plugin) =>
        plugin.id !== "situate-gmail" &&
        plugin.manifest?.dependencies?.includes("situate-gmail"),
    )
    .map((plugin) => plugin.id);
});
const showNotice = ref(false);
const showUpdateNotice = ref(false);
const updateControl =
  useTemplateRef<InstanceType<typeof SituateButton>>("updateControl");
const error = ref("");
const control = useTemplateRef<InstanceType<typeof SituateSwitch>>("control");
const id = useId();

async function read() {
  try {
    enabled.value = await invoke<boolean>(experimentCommand);
    await readInstallation();
    await loadPluginInventory();
  } catch (failure) {
    error.value = localizeError(failure);
  }
}
onMounted(read);

async function save(value: boolean) {
  pending.value = true;
  try {
    enabled.value = await invoke<boolean>(experimentCommand, {
      enabled: value,
    });
    await readInstallation();
    await loadPluginInventory();
  } catch (failure) {
    error.value = localizeError(failure);
  } finally {
    pending.value = false;
    await nextTick();
    if (!error.value) control.value?.focus();
  }
}

async function readInstallation() {
  if (!enabled.value || !props.workspaceScope) return;
  const scope = props.workspaceScope;
  installed.value = await invoke<boolean>(installCommand, {
    scope,
    install: false,
  });
  updateAvailable.value =
    installed.value &&
    (await invoke<boolean>(installCommand, {
      scope,
      install: false,
      update: true,
    }));
}

async function loadPluginInventory() {
  if (!google || !enabled.value || !props.workspaceScope) return;
  const instance = await props.plugins;
  runtime.value = instance;
  await instance?.ready;
  if (instance?.state.error) throw instance.state.error;
}

async function migrateGmail() {
  const ids = gmailDependents.value;
  if (
    migrating.value ||
    !installed.value ||
    !ids?.length ||
    !props.onMigrateGmail
  )
    return;
  migrating.value = true;
  try {
    await props.onMigrateGmail(
      t("settings.experimental.gmailMigrationAssignment", {
        plugins: ids.join(", "),
      }),
    );
  } catch (failure) {
    error.value = localizeError(failure);
  } finally {
    migrating.value = false;
  }
}

async function install(update = false) {
  if (!props.workspaceScope) return;
  installing.value = true;
  try {
    installed.value = await invoke<boolean>(installCommand, {
      scope: props.workspaceScope,
      install: true,
      ...(!google || update ? { update } : {}),
    });
    updateAvailable.value = false;
  } catch (failure) {
    error.value = localizeError(failure);
  } finally {
    installing.value = false;
  }
}

async function closeUpdate(confirmed = false) {
  showUpdateNotice.value = false;
  if (confirmed) await install(true);
  await nextTick();
  if (!error.value) {
    if (updateAvailable.value) updateControl.value?.element?.focus();
    else control.value?.focus();
  }
}

function change(value: boolean) {
  if (control.value?.element)
    control.value.element.checked = enabled.value ?? false;
  if (value) showNotice.value = true;
  else void save(false);
}

async function close(confirmed = false) {
  showNotice.value = false;
  if (confirmed) await save(true);
  else {
    await nextTick();
    control.value?.focus();
  }
}
</script>

<template>
  <section class="settings-group">
    <div class="setting-row">
      <div>
        <label :for="`${id}-connection`">{{
          t(
            google
              ? "settings.experimental.google"
              : "settings.experimental.gmail",
          )
        }}</label>
        <p :id="`${id}-help`">
          {{
            t(
              google
                ? "settings.experimental.googleHelp"
                : "settings.experimental.gmailHelp",
            )
          }}
        </p>
      </div>
      <SituateSwitch
        :id="`${id}-connection`"
        ref="control"
        :aria-describedby="`${id}-help`"
        :model-value="enabled ?? false"
        :disabled="enabled === undefined || pending || migrating"
        @update:model-value="change"
      />
    </div>
    <div v-if="enabled && workspaceScope" class="setting-row">
      <p v-if="installed" role="status">
        {{
          t(
            google
              ? "settings.experimental.googleInstalled"
              : "settings.experimental.gmailInstalled",
          )
        }}
      </p>
      <SituateButton
        v-if="updateAvailable"
        ref="updateControl"
        :disabled="installing || pending"
        @click="google ? (showUpdateNotice = true) : install(true)"
        >{{
          t(
            google
              ? "settings.experimental.updateGoogle"
              : "settings.experimental.updateGmail",
          )
        }}</SituateButton
      >
      <SituateButton
        v-else-if="!installed"
        :disabled="installing || pending"
        @click="install()"
      >
        {{
          t(
            google
              ? "settings.experimental.installGoogle"
              : "settings.experimental.installGmail",
          )
        }}
      </SituateButton>
    </div>
    <div v-if="enabled && gmailDependents" class="setting-row">
      <div>
        <h3>{{ t("settings.experimental.gmailMigrationTitle") }}</h3>
        <p role="status">
          {{
            t(
              installed
                ? "settings.experimental.gmailMigrationConnect"
                : "settings.experimental.gmailMigrationSetup",
            )
          }}
        </p>
        <SituateButton
          v-if="installed && gmailDependents.length && onMigrateGmail"
          class="gmail-migration-action"
          variant="secondary"
          :disabled="pending || migrating"
          @click="migrateGmail"
        >
          {{ t("settings.experimental.migrateGmail") }}
        </SituateButton>
      </div>
    </div>
  </section>
  <SituateDialog
    v-if="showNotice"
    :open="true"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-notice`"
    @cancel.prevent="close()"
  >
    <template #header>
      <h2 :id="`${id}-title`">
        {{
          t(
            google
              ? "settings.experimental.enableGoogleTitle"
              : "settings.experimental.enableTitle",
          )
        }}
      </h2>
    </template>
    <p :id="`${id}-notice`">
      {{
        t(
          google
            ? "settings.experimental.googleNotice"
            : "settings.experimental.notice",
        )
      }}
    </p>
    <template #actions>
      <SituateButton variant="secondary" autofocus @click="close()">
        {{ t("settings.experimental.cancel") }}
      </SituateButton>
      <SituateButton @click="close(true)">
        {{
          t(
            google
              ? "settings.experimental.enableGoogle"
              : "settings.experimental.enable",
          )
        }}
      </SituateButton>
    </template>
  </SituateDialog>
  <SituateDialog
    v-if="showUpdateNotice"
    :open="true"
    :aria-labelledby="`${id}-update-title`"
    :aria-describedby="`${id}-update-notice`"
    @cancel.prevent="closeUpdate()"
  >
    <template #header>
      <h2 :id="`${id}-update-title`">
        {{ t("settings.experimental.updateGoogleTitle") }}
      </h2>
    </template>
    <p :id="`${id}-update-notice`">
      {{ t("settings.experimental.updateGoogleNotice") }}
    </p>
    <template #actions>
      <SituateButton variant="secondary" autofocus @click="closeUpdate()">{{
        t("settings.experimental.cancel")
      }}</SituateButton>
      <SituateButton @click="closeUpdate(true)">{{
        t("settings.experimental.updateGoogle")
      }}</SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog v-if="error" :open="true" :message="error" @dismiss="error = ''">
    <template v-if="enabled === undefined" #actions>
      <SituateButton
        @click="
          error = '';
          read();
        "
      >
        {{ t("settings.experimental.retry") }}
      </SituateButton>
    </template>
  </ErrorDialog>
</template>

<style scoped>
.gmail-migration-action {
  margin-block-start: var(--situate-space-3);
}
</style>
