<template>
  <span class="unread-dot" aria-hidden="true" />
</template>

<style scoped>
.unread-dot {
  display: inline-grid;
  place-items: center;
  flex: 0 0 16px;
  width: 16px;
  height: 16px;
}
.unread-dot::before {
  content: "";
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--situate-accent-strong, var(--situate-violet-deep));
}
</style>
