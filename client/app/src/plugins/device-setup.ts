import type { DeepReadonly } from "vue";
import type { SetupPackage } from "./types";
import type { RuntimePlugin } from "./runtime";

type Plugin = DeepReadonly<RuntimePlugin>;
export function needsSetup(plugin: Plugin) {
  return plugin.deviceSetupRequired || plugin.blockedBy?.reason === "platform";
}

export function needsReview(plugin: Plugin) {
  return !!(
    plugin.activationPending &&
    plugin.manifest &&
    (!plugin.manifest.platforms?.length ||
      plugin.manifest.deviceSetup === undefined)
  );
}

export function canSetUp(plugin: Plugin) {
  return (
    !!plugin.manifest &&
    !plugin.requiredAppVersion &&
    (!plugin.error || plugin.blockedBy?.reason === "platform") &&
    !!(
      plugin.activationPending ||
      needsSetup(plugin) ||
      plugin.manifest.deviceSetup
    )
  );
}

export function setupKey(plugin: Plugin) {
  return JSON.stringify([
    plugin.id,
    plugin.incarnation,
    plugin.manifest?.deviceSetup && plugin.manifest.deviceSetup.version,
    plugin.blockedBy?.reason === "platform",
  ]);
}

export function setupPlan(
  plugins: readonly Plugin[],
  selected: ReadonlySet<string>,
  mode: "automatic" | "setup" | "enable",
) {
  const available = new Set(
    plugins.filter((p) => p.status === "loaded").map((p) => p.id),
  );
  const pending = new Map(
    plugins.filter((p) => selected.has(p.id)).map((p) => [p.id, p]),
  );
  const packages: SetupPackage[] = [];
  // Only dependencies that have already started or are selected earlier in this
  // batch can satisfy a consumer. Cycles and missing dependencies stay pending.
  let previous;
  do {
    previous = pending.size;
    for (const [id, p] of pending) {
      if (
        !p.activationPending ||
        !p.incarnation ||
        !p.offer ||
        !p.manifest ||
        p.requiredAppVersion ||
        p.error ||
        needsSetup(p) ||
        (mode !== "enable" && needsReview(p)) ||
        (mode === "automatic" && (!p.offer.suggested || p.offer.deferred)) ||
        p.manifest.dependencies?.some((dep) => !available.has(dep))
      )
        continue;
      packages.push({
        pluginId: id,
        incarnation: p.incarnation,
        revision: p.offer.revision,
      });
      available.add(id);
      pending.delete(id);
    }
  } while (pending.size < previous);
  return {
    packages,
    development: [...pending.keys()],
    review: [...pending.values()].some(needsReview),
  };
}
