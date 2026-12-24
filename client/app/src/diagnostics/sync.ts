import { t } from "@situate/localization";
import { attributes } from "../../../contracts/diagnostics.json";

export interface SyncProblem {
  id: string;
  stage: string;
  code: string;
  httpStatus?: number;
  firstAt: number;
  lastAt: number;
  failedChecks: number;
  version: string;
  platform: string;
}

function timestamp(ms: number) {
  return Number.isSafeInteger(ms) && ms > 0 && ms <= 8.64e15
    ? new Date(ms).toISOString()
    : t("diagnostics.unknown");
}

export function syncDetails(problem: SyncProblem, includeTrace: boolean) {
  const unknown = t("diagnostics.unknown");
  const { stage, code, httpStatus, failedChecks, platform, version, id } =
    problem;
  const details = t("syncProblem.details", {
    stage:
      attributes.stage.includes(stage) && stage.startsWith("sync_")
        ? stage
        : unknown,
    code: attributes.error_code.includes(code) ? code : unknown,
    first: timestamp(problem.firstAt),
    last: timestamp(problem.lastAt),
    count:
      Number.isSafeInteger(failedChecks) && failedChecks > 0
        ? failedChecks
        : unknown,
    version: /^\d+\.\d+\.\d+$/.test(version) ? version : unknown,
    platform: ["macos", "windows", "ios"].includes(platform)
      ? platform
      : unknown,
  });
  const lines = [details];
  if (
    httpStatus !== undefined &&
    Number.isInteger(httpStatus) &&
    httpStatus >= 100 &&
    httpStatus <= 599
  )
    lines.push(t("syncProblem.httpStatus", { status: String(httpStatus) }));
  if (includeTrace && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(id))
    lines.push(t("syncProblem.trace", { id }));
  return lines.join("\n");
}
