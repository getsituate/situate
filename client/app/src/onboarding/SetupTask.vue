<template>
  <div class="setup-task">
    <div class="setup-task-scroll">
      <slot />
    </div>
    <slot name="progress" />
    <footer class="setup-bottom-actions">
      <slot name="actions" />
    </footer>
  </div>
</template>

<style>
.setup-task {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  min-height: 0;
}
.setup-task .setup-task-scroll {
  flex: 1;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  align-content: start;
  gap: var(--situate-space-4);
  min-height: 0;
  overflow: auto;
  overscroll-behavior: contain;
  padding: var(--situate-space-1-5) var(--situate-space-1-5)
    var(--situate-space-3);
  margin: calc(-1 * var(--situate-space-1-5))
    calc(-1 * var(--situate-space-1-5)) 0;
}
.setup-task .setup-bottom-actions {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
  margin: 0;
  border-top: 1px solid var(--situate-line);
  padding: var(--situate-space-3) 0 0;
}
.setup-bottom-actions .situate-button {
  min-height: var(--situate-target-min);
  font-size: var(--situate-text-small);
  padding-block: var(--situate-space-2);
}
.setup-bottom-actions .situate-button--primary {
  margin-inline-start: auto;
  min-width: min(8rem, 100%);
}
.setup-bottom-actions .situate-button-label {
  overflow-wrap: normal;
  hyphens: auto;
}
@container setup-task (width < 420px) {
  .setup-bottom-actions .situate-button {
    padding: var(--situate-space-1) var(--situate-space-1-5);
    line-height: 1.2;
  }
  .setup-bottom-actions .situate-button--primary {
    min-width: min(6rem, 100%);
    padding-inline: var(--situate-space-3);
  }
}
@container setup-task (15rem <= width < 420px) {
  .setup-task .setup-bottom-actions {
    flex-wrap: nowrap;
    gap: var(--situate-space-1);
  }
  .setup-bottom-actions .situate-button--ghost {
    flex: none;
  }
}
@container setup-task (width < 300px) {
  .setup-bottom-actions .situate-button {
    padding-inline: var(--situate-space-1);
  }
  .setup-bottom-actions .situate-button--primary {
    min-width: min(5rem, 100%);
    padding-inline: var(--situate-space-2);
  }
}
</style>
