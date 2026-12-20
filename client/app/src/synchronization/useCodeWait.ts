import { computed, onScopeDispose, ref } from "vue";
import { t } from "@situate/localization";

export function useCodeWait() {
  const remaining = ref<number>();
  let timer: number | undefined;

  function clear() {
    window.clearInterval(timer);
    timer = undefined;
    remaining.value = undefined;
  }
  onScopeDispose(clear);

  function start(cause: unknown) {
    clear();
    const seconds = (cause as { retryAfterSeconds?: unknown } | null)
      ?.retryAfterSeconds;
    if (
      typeof seconds !== "number" ||
      !Number.isInteger(seconds) ||
      seconds < 1 ||
      seconds > 3600
    )
      return;
    const until = Date.now() + seconds * 1000;
    remaining.value = seconds;
    timer = window.setInterval(() => {
      remaining.value = Math.max(0, Math.ceil((until - Date.now()) / 1000));
      if (!remaining.value) window.clearInterval(timer);
    }, 1000);
  }

  const message = computed(() => {
    const seconds = remaining.value;
    if (seconds === undefined) return;
    if (!seconds) return t("syncPilot.requestCodeNow");
    if (seconds < 60) return t("syncPilot.requestCodeInSeconds", { seconds });
    return t("syncPilot.requestCodeInMinutes", {
      minutes: Math.floor(seconds / 60),
      seconds: seconds % 60,
    });
  });
  return { start, clear, message, ticking: computed(() => !!remaining.value) };
}
