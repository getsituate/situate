import { invoke } from "@tauri-apps/api/core";
import { onMounted, onUnmounted, ref, watch } from "vue";

const preference = "situate.experimental.sync-pilot";

export function useSyncPilot(desktop: () => boolean) {
  const enabled = ref(false);
  const availability = ref<boolean | null>(null);

  function load() {
    try {
      enabled.value = localStorage.getItem(preference) === "enabled";
    } catch {
      enabled.value = false;
    }
  }
  function storageChanged(event: StorageEvent) {
    if (
      event.storageArea === localStorage &&
      (event.key === preference || event.key === null)
    )
      load();
  }
  onMounted(() => {
    load();
    window.addEventListener("storage", storageChanged);
  });
  onUnmounted(() => window.removeEventListener("storage", storageChanged));

  watch([enabled, desktop], async ([optedIn, isDesktop], _, onCleanup) => {
    availability.value = null;
    if (!optedIn || !isDesktop) return;
    let current = true;
    onCleanup(() => {
      current = false;
    });
    const reply = await syncAccount({ action: "availability" }).catch(
      () => undefined,
    );
    if (current)
      availability.value = reply?.kind === "availability" && reply.available;
  });

  return {
    enabled,
    availability,
    setEnabled(value: boolean) {
      if (value) localStorage.setItem(preference, "enabled");
      else localStorage.removeItem(preference);
      enabled.value = value;
    },
  };
}

type Request =
  | { action: "availability" | "cancel" }
  | { action: "session" | "requestCode" | "signOutAll"; email: string }
  | { action: "verifyCode"; email: string; challengeId: string; code: string }
  | { action: "confirmCreation"; email: string; challengeId: string };

type Reply =
  | { kind: "availability"; available: boolean }
  | { kind: "session"; hasSavedSession: boolean }
  | { kind: "codeSent"; challengeId: string }
  | { kind: "creationRequired" | "signedIn" | "cancelled" }
  | { kind: "signedOutAll"; credentialCleanupPending?: boolean };

export function syncAccount(request: Request) {
  return invoke<Reply>("sync_account", { request });
}
