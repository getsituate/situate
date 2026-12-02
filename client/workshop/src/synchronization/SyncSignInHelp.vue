<script setup lang="ts">
import { ref, useId } from "vue";
import { SituateButton, SituateDialog } from "../ui";
import copy from "../localization/en.synchronization.json";

const open = ref(false);
const title = useId();
function show(event: MouseEvent) {
  (event.currentTarget as HTMLElement).focus();
  open.value = true;
}
</script>

<template>
  <SituateButton
    class="sign-in-help"
    variant="ghost"
    size="small"
    @click="show"
  >
    {{ copy.noInbox }}
  </SituateButton>
  <SituateDialog
    :open="open"
    :aria-labelledby="title"
    @cancel.prevent="open = false"
  >
    <template #header
      ><h2 :id="title">{{ copy.noInboxTitle }}</h2></template
    >
    <p>{{ copy.noInboxSignedIn }}</p>
    <p>
      {{ copy.noInboxSignedOut }}
      <strong>{{ copy.accountSupportAddress }}</strong>
    </p>
    <p>{{ copy.noInboxSupportLimits }}</p>
    <template #actions>
      <SituateButton size="small" autofocus @click="open = false">{{
        copy.closeSignInHelp
      }}</SituateButton>
    </template>
  </SituateDialog>
</template>

<style scoped>
.sign-in-help {
  justify-self: start;
  padding-inline: var(--situate-space-1);
}
</style>
