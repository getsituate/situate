import { t } from "@situate/localization";
import type { GuideStep } from "./GuideOverlay.vue";

export type MethodPhase = "intro" | "document";

export function methodGuideStep(phase: MethodPhase, paneId: string): GuideStep {
  if (phase === "intro")
    return {
      id: phase,
      anchors: [],
      title: t("firstSteps.method.introTitle"),
      text: t("firstSteps.method.introHint"),
      progress: t("firstSteps.method.progress", { step: 1 }),
      action: t("firstSteps.method.introAction"),
    };
  return {
    id: phase,
    anchors: [
      {
        selector: `[data-pane="${CSS.escape(paneId)}"] [data-working-method-document]`,
        padding: 12,
      },
    ],
    title: t("firstSteps.method.documentTitle"),
    text: t("firstSteps.method.documentHint"),
    progress: t("firstSteps.method.progress", { step: 2 }),
    action: t("firstSteps.method.draftButton"),
  };
}
