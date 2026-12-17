<script setup lang="ts">
import { SituateIcon } from "../../ui";
</script>

<template>
  <div class="duo-navigation" aria-hidden="true" inert>
    <div class="actions">
      <SituateIcon name="back" />
      <SituateIcon name="more" />
    </div>
    <div class="tabs">
      <SituateIcon name="chat" />
      <SituateIcon name="folder" />
      <SituateIcon name="search" />
    </div>
  </div>
</template>

<style scoped>
.duo-navigation {
  position: absolute;
  top: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  container-type: size;
  overflow: hidden;
  pointer-events: none;
  color: color-mix(in srgb, var(--situate-muted) 76%, transparent);
}
.duo-navigation[data-pose="closed"] {
  --top-clearance: 174px;
}
.duo-navigation:is([data-pose="sideways"], [data-pose="tent"]) {
  --top-clearance: 82px;
}
.actions,
.tabs {
  display: grid;
  padding: 4px;
  border: 1px solid var(--situate-line);
  border-radius: 30px;
  background: var(--situate-surface);
  box-shadow: 0 2px 6px color-mix(in srgb, var(--situate-ink) 6%, transparent);
}
.actions {
  margin-top: clamp(12px, 100cqh - 268px, var(--top-clearance, 124px));
  margin-bottom: auto;
}
.tabs {
  margin-bottom: 12px;
}
.situate-icon {
  width: 44px;
  height: 44px;
  padding: 10px;
}
@container (height < 320px) {
  .situate-icon:not(:first-child) {
    display: none;
  }
  .actions {
    margin-top: clamp(12px, 100cqh - 136px, var(--top-clearance, 124px));
  }
}
</style>
