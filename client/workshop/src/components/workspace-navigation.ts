import type { ComputedRef, InjectionKey } from "vue";

export const workspaceNavigationNotice: InjectionKey<
  ComputedRef<string | undefined>
> = Symbol("workspace-navigation-notice");
