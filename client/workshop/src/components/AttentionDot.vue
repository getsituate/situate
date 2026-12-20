<template>
  <span class="attention-dot" aria-hidden="true" />
</template>

<style scoped>
.attention-dot {
  position: absolute;
  inset-block-start: var(--situate-space-2);
  inset-inline-end: var(--situate-space-2);
  box-sizing: border-box;
  inline-size: var(--situate-space-2);
  block-size: var(--situate-space-2);
  border: var(--situate-stroke-divider) solid var(--situate-ink);
  border-radius: var(--situate-radius-pill);
  background: var(--situate-tangerine);
  pointer-events: none;
}
@media (forced-colors: active) {
  .attention-dot {
    border-color: ButtonText;
  }
}
</style>
