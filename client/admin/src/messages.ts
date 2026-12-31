import { ApiError } from "./api";

export const messages = {
  title: "Situate Support",
  production: "Production",
  test: "Test",
  end: "No more results.",
  signin: "Sign in",
  email: "Email address",
  send: "Request code",
  sending: "Requesting code…",
  checking: "Checking code…",
  check: "Check your email",
  instructions:
    "If this address has access, you’ll receive a code valid for 10 minutes.",
  signInCode: "Six-digit code",
  invalid: "The code is incorrect or has expired.",
  resend: "Request another code",
  change: "Change address",
  logout: "Sign out",
  expired: "Your session has ended. Sign in again.",
  sessionError: "Could not check your session. You may still be signed in.",
  recheck: "Check session again",
  logoutError: "Could not confirm sign-out. Try again to end your session.",
  retry: "Try again",
  wait: "Too many attempts. Try again later.",
  failed: "Could not complete the request. Try again.",
  denied: "You don’t have access to this information.",
  badInput: "Check your entry and try again.",
  loading: "Loading…",
  close: "Close",
  error: "Request failed",
  reports: "Bug reports",
  tokens: "Report tokens",
  tokenScope:
    "Each token can read all bug reports for 30 days. It can’t access sync accounts.",
  createToken: "Create token",
  creatingToken: "Creating token…",
  saveToken: "Copy this token now. You won’t be able to see it again.",
  tokenId: "Token ID",
  copyToken: "Copy token",
  copied: "Copied",
  copyFailed: "Select the token and copy it manually.",
  noTokens: "No active tokens.",
  created: "Created",
  expires: "Expires",
  revoke: "Revoke",
  revoking: "Revoking…",
  confirmRevoke: "Revoke this token? Any tool using it will lose access.",
  cancel: "Cancel",
  tokenLimit: "Revoke an active token before creating another one.",
  tokenUncertain:
    "Couldn’t confirm the change. Check the list before trying again. Revoke any new token you couldn’t save.",
  reloadTokens: "Check token list",
  accounts: "Sync accounts",
  refresh: "Refresh",
  previous: "Previous",
  next: "Next",
  page: "Page",
  search: "Search",
  query: "Full email address or account ID",
  none: "No matching account.",
  missing: "This report is no longer available.",
  emptyReports: "No reports in the last 30 days.",
  emptyAccounts: "No accounts found.",
  received: "Received",
  platform: "Platform",
  version: "App version",
  architecture: "Architecture",
  id: "Report ID",
  accountId: "Account ID",
  report: "Bug report",
  account: "Sync account",
  description: "Description",
  noDescription: "No description provided.",
  incidents: "Incidents",
  events: "Events",
  source: "Source",
  count: "Occurrences",
  devices: "Registered devices",
  sessions: "Current sessions",
  copies: "Active online copies",
  storage: "Storage",
  usage: "Used",
  staged: "Pending uploads included",
  limit: "Storage limit",
  category: "Category",
  action: "Action",
  component: "Component",
  outcome: "Outcome",
  code: "Code",
  errorType: "Error type",
  scriptLine: "Line",
  scriptColumn: "Column",
  durationMs: "Duration (ms)",
  httpStatus: "HTTP status",
  stage: "Stage",
} as const;

export function date(value: number) {
  return new Date(value).toLocaleString("en", {
    dateStyle: "medium",
    timeStyle: "medium",
  });
}
export function bytes(value: number) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
  const index = Math.min(
    units.length - 1,
    Math.max(0, Math.floor(Math.log2(value) / 10)),
  );
  return (
    (value / 1024 ** index).toLocaleString("en", {
      maximumFractionDigits: 2,
    }) +
    " " +
    units[index]
  );
}
export function status(error: unknown) {
  return error instanceof ApiError ? error.status : 0;
}
export function problem(error: unknown) {
  switch (status(error)) {
    case 400:
      return messages.badInput;
    case 403:
      return messages.denied;
    case 429:
      return (
        messages.wait +
        (error instanceof ApiError && error.retryAfter
          ? " (" + error.retryAfter + " s)"
          : "")
      );
    default:
      return messages.failed;
  }
}
