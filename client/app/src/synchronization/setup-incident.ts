import {
  captureIncident,
  openIncident,
  recoveryState,
} from "../errors/runtime";

export function showSetupIncident(
  scope: string,
  code:
    | "syncSetup.prepareFailed"
    | "syncSetup.useLocalFailed"
    | "syncSetup.fileHistoryUnavailable"
    | "syncSetup.unsupportedWorkspace"
    | "syncSetup.uploadUnconfirmed",
  page: "unexpected" | "report" = "unexpected",
) {
  const incident = captureIncident("synchronization", code, scope, false);
  // A new user attempt may reopen a dismissed incident, but never interrupt another report.
  if (!recoveryState.page) openIncident(incident, page);
}
