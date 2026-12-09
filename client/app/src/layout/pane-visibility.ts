import type { InjectionKey, Ref } from "vue";

export const paneVisibility: InjectionKey<Readonly<Ref<boolean>>> =
  Symbol("paneVisibility");
