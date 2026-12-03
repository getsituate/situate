import type { InjectionKey } from "vue";
import type { PresentationValue, ViewTarget } from "./navigation";

export const openInNewTabKey: InjectionKey<
  (target: ViewTarget, presentation?: PresentationValue) => void
> = Symbol("openInNewTab");
