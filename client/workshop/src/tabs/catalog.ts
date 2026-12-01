import { views } from "../navigation/fixtures";
import { pinnableViews, viewNames, type PinnedView } from "./model";

export function catalogView(id: PinnedView) {
  return {
    id,
    label: viewNames[id],
    icon:
      id === "activity"
        ? ("history" as const)
        : (views.find((view) => view.id === id)?.icon ??
          ("documents" as const)),
  };
}
export const viewCatalog = pinnableViews.map(catalogView);
