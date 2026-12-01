const versionPattern = /^(?:0|[1-9]\d{0,19})(?:\.(?:0|[1-9]\d{0,19})){2}$/;

export function requiredVersionFromError(error: unknown): string | undefined {
  const message = error instanceof Error ? error.message : error;
  if (
    typeof message !== "string" ||
    !message.startsWith("{") ||
    message.length > 192
  )
    return;
  try {
    const value: unknown = JSON.parse(message);
    if (
      !value ||
      typeof value !== "object" ||
      !("key" in value) ||
      value.key !== "native.plugins.requiresAppVersion" ||
      !("params" in value)
    )
      return;
    const params = value.params;
    if (
      params &&
      typeof params === "object" &&
      "version" in params &&
      typeof params.version === "string" &&
      versionPattern.test(params.version)
    )
      return params.version;
  } catch {
    // Non-native errors need not be JSON.
  }
}
