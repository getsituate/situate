import { t, localizeError } from "@situate/localization";
import { syncDetails } from "../diagnostics/sync";
import type { Incident } from "./runtime";

const descriptionLimit = 4000;
const separator = "\n\n";

export function availableDescriptionLength(evidence?: string) {
  return descriptionLimit - (evidence ? evidence.length + separator.length : 0);
}

export function reportDescription(description: string, evidence?: string) {
  return [description, evidence].filter(Boolean).join(separator);
}

export function incidentReportEvidence(lines: string[]) {
  const minimumDescriptionLength = 2000;
  const evidence = lines.join("\n");
  if (availableDescriptionLength(evidence) >= minimumDescriptionLength)
    return evidence;
  const omitted = t("errorRecovery.evidenceOmitted");
  const limit =
    availableDescriptionLength(omitted) - minimumDescriptionLength - 1;
  const end = evidence.lastIndexOf("\n", limit);
  return end < 0 ? omitted : `${evidence.slice(0, end)}\n${omitted}`;
}

const safeVersion = (version: string) =>
  /^[0-9A-Za-z.+-]{1,64}$/.test(version) ? version : "unknown";

export function incidentDetails(incident: Incident, version: string): string {
  if (incident.syncProblem)
    return [
      localizeError(incident.code),
      syncDetails(incident.syncProblem, true),
    ].join("\n");
  return t("errorRecovery.technical", {
    id: incident.id,
    boundary: incident.boundary,
    code: incident.code,
    version: safeVersion(version),
  });
}
export function recoveryReportEvidence(
  incident: Incident,
  version: string,
): string {
  if (incident.syncProblem)
    return [
      localizeError(incident.code),
      syncDetails(incident.syncProblem, false),
    ].join("\n");
  return t("errorRecovery.reportTechnical", {
    boundary: incident.boundary,
    code: incident.code,
    version: safeVersion(version),
  });
}
