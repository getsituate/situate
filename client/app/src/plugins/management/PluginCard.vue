<script setup lang="ts">
import { computed, useId, type DeepReadonly } from "vue";
import { t } from "@situate/localization";
import "@situate/localization/plugin-management";
import type { RuntimePlugin } from "../runtime";
import {
  pluginDisplayName,
  pluginManagementGroup,
  pluginSettingsId,
} from "../management";
import PluginCardActions from "./PluginCardActions.vue";
const props = defineProps<{
  plugin: DeepReadonly<RuntimePlugin>;
  consumers: readonly { id: string; name: string }[];
  blockedByName?: string;
  canEnable: boolean;
  busy: boolean;
}>();
const titleId = useId();
const group = computed(() => pluginManagementGroup(props.plugin));
const blockedMessage = computed(() => {
  const blocked = props.plugin.blockedBy;
  if (!blocked) return undefined;
  const name = props.blockedByName || blocked.pluginId;
  switch (blocked.reason) {
    case "missing":
      return t("pluginManagement.missingDependency", { name });
    case "disabled":
      return t("pluginManagement.disabledDependency", { name });
    case "cyclic":
      return t("pluginManagement.cyclicDependency", { name });
    case "platform":
      return t("pluginManagement.unavailablePlatform", { name });
    case "dependency":
      return t("pluginManagement.failedDependency", { name });
    case "version":
      return t("pluginManagement.dependencyRequiresAppVersion", {
        name,
        version: blocked.version,
      });
  }
  return undefined;
});
const emit = defineEmits<{
  uninstall: [];
  develop: [];
  update: [];
  resume: [];
  settings: [];
  inspect: [event: MouseEvent];
  toggle: [event: MouseEvent];
}>();
</script>
<template>
  <article
    class="plugin-row plugin-card-plain"
    :data-plugin-id="plugin.id"
    :aria-labelledby="titleId"
  >
    <div class="plugin-card-top">
      <h3 :id="titleId" data-localization-content="user">
        {{ pluginDisplayName(plugin) }}
      </h3>
      <span
        class="plugin-availability"
        :class="{ 'plugin-enabled': plugin.status === 'loaded' }"
        >{{
          plugin.requiredAppVersion
            ? t("native.plugins.requiresAppVersion", {
                version: plugin.requiredAppVersion,
              })
            : plugin.deviceSetupRequired ||
                plugin.blockedBy?.reason === "platform"
              ? t("pluginManagement.needsSetup")
              : plugin.status === "loaded"
                ? t("pluginManagement.enabled")
                : plugin.status === "failed"
                  ? t("pluginManagement.failed")
                  : plugin.status === "suppressed"
                    ? t("pluginManagement.suppressed")
                    : t("pluginManagement.disabled")
        }}</span
      >
    </div>
    <div class="plugin-row-content">
      <p v-if="plugin.manifest?.kind" class="plugin-kind">
        {{
          group === "source"
            ? t("pluginManagement.sourceKind")
            : group === "connection"
              ? t("pluginManagement.connectionKind")
              : t("pluginManagement.toolKind")
        }}
      </p>
      <p v-if="plugin.manifest?.description" data-localization-content="user">
        {{ plugin.manifest.description }}
      </p>
      <p v-if="blockedMessage" class="plugin-blocked">{{ blockedMessage }}</p>
      <p v-if="group !== 'tool'">
        {{ t("pluginManagement.accessUnverified") }}
      </p>
      <template v-if="consumers.length">
        <p>{{ t("pluginManagement.declaredConsumers") }}</p>
        <ul class="plugin-consumers">
          <li
            v-for="consumer in consumers"
            :key="consumer.id"
            data-localization-content="user"
          >
            {{ consumer.name }}
          </li>
        </ul>
      </template>
      <p v-else-if="group !== 'tool'">
        {{ t("pluginManagement.noDeclaredConsumers") }}
      </p>
    </div>
    <PluginCardActions
      :name="pluginDisplayName(plugin)"
      @uninstall="emit('uninstall')"
      :enabled="plugin.enabled"
      :can-enable="canEnable"
      :needs-setup="
        plugin.deviceSetupRequired || plugin.blockedBy?.reason === 'platform'
      "
      :has-settings="!!plugin.settingsId"
      :can-open-settings="!!pluginSettingsId(plugin)"
      :busy="busy"
      :suspended="plugin.status === 'suppressed' && plugin.enabled"
      @resume="emit('resume')"
      :update-available="
        plugin.status === 'loaded' &&
        plugin.offer?.suggested &&
        plugin.offer.revision !== plugin.revision
      "
      @update="emit('update')"
      @develop="emit('develop')"
      @settings="emit('settings')"
      @inspect="emit('inspect', $event)"
      @toggle="emit('toggle', $event)"
    />
    <slot name="device-settings" />
  </article>
</template>
<style scoped>
.plugin-consumers {
  margin: 0;
  padding-inline-start: var(--situate-space-5);
  font-size: var(--situate-text-small);
  color: var(--situate-muted);
  overflow-wrap: anywhere;
}
</style>
