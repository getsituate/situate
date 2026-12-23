import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, ref, watch } from "vue";

export function readSyncPilotPreference() {
  return invoke<boolean | null>("sync_pilot_preference").catch(() => null);
}

export function useSyncPilot(eligible: () => boolean = () => true) {
  const preference = ref<boolean | null>(null);
  watch(
    eligible,
    async (allowed, _, onCleanup) => {
      preference.value = null;
      if (!allowed) return;
      let current = true;
      let latest: boolean | undefined;
      let available = false;
      const listening = listen<boolean>(
        "sync-pilot-preference-changed",
        ({ payload }) => {
          if (!current) return;
          latest = payload;
          if (available) preference.value = payload;
        },
      ).catch(() => undefined);
      onCleanup(() => {
        current = false;
        void listening.then((stop) => stop?.());
      });
      await listening;
      if (!current) return;
      const value = await readSyncPilotPreference();
      if (!current || typeof value !== "boolean") return;
      available = true;
      preference.value = latest ?? value;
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

export interface AccountSession {
  sessionId: string;
  hostname: string | null;
  current: boolean;
}

type Request =
  | { action: "listSessions"; email: string }
  | {
      action: "signOutSession";
      email: string;
      callerSessionId: string;
      sessionId: string;
    }
  | { action: "cancel"; attemptId: string }
  | { action: "requestCode"; email: string; attemptId: string }
  | { action: "session" | "signOut" | "signOutAll"; email: string }
  | { action: "savedAccounts"; scope?: string }
  | { action: "verifyCode"; email: string; challengeId: string; code: string }
  | { action: "confirmCreation"; email: string; challengeId: string };

type Reply =
  | { kind: "sessions"; sessions: AccountSession[] }
  | { kind: "sessionEnded" | "sessionChanged" }
  | { kind: "session"; hasSavedSession: boolean }
  | { kind: "savedAccounts"; emails: string[] }
  | { kind: "codeSent"; challengeId: string }
  | { kind: "creationRequired" | "signedIn" | "cancelled" | "signedOut" }
  | { kind: "signedOutAll"; credentialCleanupPending?: boolean };

export function syncAccount(request: Request) {
  return invoke<Reply>("sync_account", { request });
}

export async function savedSignIns(scope?: string): Promise<string[]> {
  try {
    const reply = await syncAccount({
      action: "savedAccounts",
      ...(scope === undefined ? {} : { scope }),
    });
    if (reply.kind !== "savedAccounts") throw new Error();
    return reply.emails;
  } catch (cause) {
    // Sign-ins belong to a service. Without one, none can be selected.
    if ((cause as { reason?: unknown } | null)?.reason === "notConfigured")
      return [];
    throw cause;
  }
}
