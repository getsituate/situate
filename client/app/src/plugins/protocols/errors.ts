// Outcome belongs to the failed operation, not the invocation's earlier writes.
export type FailureOutcome = "none" | "failed" | "unknown";

function failureCode(message: string) {
  switch (message) {
    case "ipc_invalid_arguments":
    case "native.plugins.checkInvalid":
    case "native.plugins.oauthInvalid":
    case "native.plugins.formatInvalid":
    case "native.plugins.mimeInvalid":
      return "invalid";
    case "native.plugins.networkLimit":
    case "native.plugins.formatLimit":
    case "native.plugins.spoolUnavailable":
      return "limit";
    case "native.plugins.oauthInteractive":
    case "native.plugins.oauthDeviceRequired":
    case "native.plugins.oauthExpired":
    case "native.plugins.credentialMissing":
    case "native.plugins.pop3AuthFailed":
    case "native.plugins.imapAuthFailed":
      return "authorization";
    case "native.plugins.imapIdentityChanged":
      return "identityChanged";
    case "native.plugins.oauthConflict":
      return "conflict";
    case "native.plugins.hostCancelled":
      return "cancelled";
    case "native.plugins.protocolTimeout":
      return "timeout";
    case "native.plugins.tlsFailed":
      return "tls";
    case "native.plugins.smtpUncertain":
    case "native.plugins.smtpFailed":
      return "delivery";
    case "native.plugins.oauthRevokeUncertain":
      return "revocation";
    case "native.plugins.oauthRefreshUncertain":
      return "tokenRefresh";
    case "native.plugins.networkFailed":
    case "native.plugins.httpUncertain":
      return "network";
    default:
      return "failed";
  }
}

export function serviceError(
  message: string,
  outcome: FailureOutcome = "none",
) {
  const code = failureCode(message);
  const error =
    code === "invalid"
      ? new TypeError(message)
      : code === "limit"
        ? new RangeError(message)
        : new Error(message);
  return Object.assign(error, { code, outcome });
}
