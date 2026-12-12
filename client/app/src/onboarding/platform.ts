import type { InjectionKey, Ref } from "vue";

export const mobileOnboarding: InjectionKey<Readonly<Ref<boolean>>> =
  Symbol("mobile-onboarding");

export function supportsFirstDay(scope: string, mobile = false): boolean {
  return !mobile || scope.startsWith("ios-documents:");
}
