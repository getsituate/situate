export const windowsVersion = "2.4.6";
export const windowsDownloadPath = "/releases/windows/current/download.json";
export const windowsInstallerUrl = (
  architecture,
  origin = "https://getsituate.com",
) =>
  `${origin}/releases/${windowsVersion}/Situate-${windowsVersion}-windows-${architecture}-setup.exe`;

export const windowsDownloadsFor = (origin) => ({
  version: windowsVersion,
  distribution: "direct",
  installers: Object.fromEntries(
    ["x64", "arm64"].map((architecture) => [
      architecture,
      {
        url: windowsInstallerUrl(architecture, origin),
        size: 19,
        sha256: "12".repeat(32),
      },
    ]),
  ),
});
