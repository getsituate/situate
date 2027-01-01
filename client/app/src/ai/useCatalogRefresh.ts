import { invoke } from "@tauri-apps/api/core";
import { watch } from "vue";

export function useCatalogRefresh(
  scope: () => string | undefined,
  connectionId: () => string | undefined,
) {
  watch(
    [scope, connectionId],
    ([workspace, id], _, cleanup) => {
      if (!workspace || !id) return;
      const check = async () => {
        try {
          await invoke("ai_check_model_catalog", {
            scope: workspace,
            connectionId: id,
          });
        } catch {
          // A closing workspace can reject background checks. Manual discovery reports errors.
        }
      };
      void check();
      const timer = setInterval(() => void check(), 60 * 60 * 1000);
      cleanup(() => clearInterval(timer));
    },
    { immediate: true },
  );
}
