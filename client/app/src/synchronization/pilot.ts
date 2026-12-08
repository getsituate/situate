import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, ref, watch } from "vue";

export function useSyncPilot(desktop: () => boolean) {
  const preference = ref<boolean | null>(null);
  watch(
    desktop,
    async (isDesktop, _, onCleanup) => {
      preference.value = null;
      if (!isDesktop) return;
      let current = true;
      let changed = false;
      const listening = listen<boolean>(
        "sync-pilot-preference-changed",
        ({ payload }) => {
          if (!current) return;
          changed = true;
          preference.value = payload;
        },
      ).catch(() => undefined);
      onCleanup(() => {
        current = false;
        void listening.then((stop) => stop?.());
      });
      await listening;
      if (!current) return;
      const value = await invoke<boolean | null>("sync_pilot_preference").catch(
        () => null,
      );
      if (current && !changed && typeof value === "boolean")
        preference.value = value;
    },
    { immediate: true },
  );
  return {
    enabled: computed(() => preference.value === true),
    available: computed(() => preference.value !== null),
    async setEnabled(enabled: boolean) {
      const value = await invoke<boolean | null>("sync_pilot_preference", {
        enabled,
      });
      if (value !== enabled) throw new Error();
      preference.value = value;
    },
  };
}

type Request =
  | { action: "cancel"; attemptId: string }
  | { action: "requestCode"; email: string; attemptId: string }
  | { action: "session" | "signOutAll"; email: string }
  | { action: "savedAccounts"; scope?: string }
  | { action: "verifyCode"; email: string; challengeId: string; code: string }
  | { action: "confirmCreation"; email: string; challengeId: string };

type Reply =
  | { kind: "session"; hasSavedSession: boolean }
  | { kind: "savedAccounts"; emails: string[] }
  | { kind: "codeSent"; challengeId: string }
  | { kind: "creationRequired" | "signedIn" | "cancelled" }
  | { kind: "signedOutAll"; credentialCleanupPending?: boolean };

export function syncAccount(request: Request) {
  return invoke<Reply>("sync_account", { request });
}
