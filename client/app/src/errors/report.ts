import { t, localizeError } from "@situate/localization";
import { syncDetails } from "../diagnostics/sync";
import type { Incident } from "./runtime";

export const REPORT_RECIPIENT = "bugs@getsituate.com";
export const REPORT_SUBJECT = "Situate problem report";
export const DESCRIPTION_LIMIT = 2000;
const BODY_LIMIT = 8192;
const URL_LIMIT = 24576;
const maximumDescription = "界".repeat(DESCRIPTION_LIMIT);
const safeVersion = (version: string) =>
  /^[0-9A-Za-z.+-]{1,64}$/.test(version) ? version : "unknown";
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
const controls = /(?![\n\r\t])\p{Cc}/gu;
const urlPrefix = `mailto:${REPORT_RECIPIENT}?subject=${encodeURIComponent(REPORT_SUBJECT)}&body=`;

export function fitsRecoveryDraft(body: string): boolean {
  const bytes = encoder.encode(body);
  if (bytes.length > BODY_LIMIT || body.search(controls) !== -1) return false;
  let length = urlPrefix.length;
  for (const byte of bytes) {
    const character = String.fromCharCode(byte);
    length += /[A-Za-z0-9._~-]/u.test(character) ? 1 : 3;
  }
  return length <= URL_LIMIT;
}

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

export function prepareProblemReport(
  lines: string[],
  summary = t("errorRecovery.summary"),
) {
  const omitted = t("errorRecovery.evidenceOmitted");
  const body = (description: string, evidence: string) =>
    [summary, description, evidence].filter(Boolean).join("\n\n");
  let evidence = "";
  for (const [index, line] of lines.entries()) {
    const next = index === 0 ? line : `${evidence}\n${line}`;
    if (!fitsRecoveryDraft(body(maximumDescription, `${next}\n${omitted}`))) {
      evidence = evidence ? `${evidence}\n${omitted}` : omitted;
      break;
    }
    evidence = next;
  }
  return (description: string) =>
    body(
      decoder
        .decode(encoder.encode(description.slice(0, DESCRIPTION_LIMIT)))
        .replace(controls, "")
        .replace(/\r\n?/gu, "\n")
        .trim(),
      evidence,
    );
}
