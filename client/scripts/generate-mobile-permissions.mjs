import { execFile } from "node:child_process";
import { readFile, writeFile, mkdir } from "node:fs/promises";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

const native = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "../app/src-tauri",
);
const iosPermissions = {
  NSLocalNetworkUsageDescription: "native.ai.permission.localNetwork",
  NSMicrophoneUsageDescription: "native.dictation.permission.microphoneIOS",
};
const xml = (text) =>
  text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");

async function updatePlist(
  path,
  value,
  property = "NSLocalNetworkUsageDescription",
) {
  const source = await readFile(path, "utf8");
  const entry = `<key>${property}</key><string>${xml(value)}</string>`;
  const next = source.includes(`<key>${property}</key>`)
    ? source.replace(
        new RegExp(`<key>${property}</key>\\s*<string>[\\s\\S]*?</string>`),
        entry,
      )
    : source.replace(/<\/dict>(\s*<\/plist>\s*)$/, `  ${entry}\n</dict>$1`);
  if (!next.includes(`<key>${property}</key>`)) {
    throw new Error("Invalid application Info.plist dictionary");
  }
  if (next !== source) await writeFile(path, next);
}

export async function generateMobilePermissions(
  destination = native,
  catalogs = resolve(native, "../../packages/localization/src/catalogs"),
  generatedPlist,
) {
  for (const locale of ["en", "de"]) {
    const catalog = JSON.parse(
      await readFile(resolve(catalogs, `${locale}.native.json`), "utf8"),
    );
    const entries = Object.entries(iosPermissions).map(([property, key]) => {
      const value = catalog[key];
      if (typeof value !== "string" || !value.trim())
        throw new Error(
          `Missing native permission translation: ${locale}:${key}`,
        );
      return [property, value];
    });
    const directory = resolve(
      destination,
      "ios-permissions",
      `${locale}.lproj`,
    );
    await mkdir(directory, { recursive: true });
    await writeFile(
      resolve(directory, "InfoPlist.strings"),
      entries
        .map(
          ([property, value]) => `"${property}" = ${JSON.stringify(value)};\n`,
        )
        .join(""),
    );
    if (locale === "en") {
      for (const [property, value] of entries) {
        await updatePlist(resolve(destination, "Info.plist"), value, property);
        if (generatedPlist) await updatePlist(generatedPlist, value, property);
      }
    }
  }
}

const googleCallbackName = "com.getsituate.google-ios-test";

export function googleCallbackTypes(existing, clientId = "") {
  const match = /^([a-z0-9-]{1,128})\.apps\.googleusercontent\.com$/iu.exec(
    clientId,
  );
  if (clientId && !match)
    throw new Error(
      "Set SITUATE_GOOGLE_IOS_TEST_CLIENT_ID to a valid Google iOS client ID.",
    );
  if (!Array.isArray(existing))
    throw new Error("Invalid CFBundleURLTypes in Info.plist");
  const types = existing.filter(
    (type) => type?.CFBundleURLName !== googleCallbackName,
  );
  if (match) {
    const scheme = `com.googleusercontent.apps.${match[1]}`;
    if (types.some((type) => type?.CFBundleURLSchemes?.includes(scheme)))
      throw new Error("Google OAuth callback scheme is already registered");
    types.push({
      CFBundleURLName: googleCallbackName,
      CFBundleURLSchemes: [scheme],
    });
  }
  return types;
}

async function registerGoogleCallback(plist, clientId) {
  const execute = promisify(execFile);
  const { stdout } = await execute("plutil", [
    "-convert",
    "json",
    "-o",
    "-",
    plist,
  ]);
  const info = JSON.parse(stdout);
  const previous = info.CFBundleURLTypes ?? [];
  const types = googleCallbackTypes(previous, clientId);
  if (JSON.stringify(previous) === JSON.stringify(types)) return;
  if (types.length === 0) {
    await execute("plutil", ["-remove", "CFBundleURLTypes", plist]);
  } else {
    await execute("plutil", [
      info.CFBundleURLTypes ? "-replace" : "-insert",
      "CFBundleURLTypes",
      "-json",
      JSON.stringify(types),
      plist,
    ]);
  }
}

export async function generateMacPermissions(
  destination = native,
  catalogs = resolve(native, "../../packages/localization/src/catalogs"),
) {
  const key = "native.dictation.permission.microphone";
  for (const locale of ["en", "de"]) {
    const catalog = JSON.parse(
      await readFile(resolve(catalogs, `${locale}.native.json`), "utf8"),
    );
    const value = catalog[key];
    if (typeof value !== "string" || !value.trim())
      throw new Error(
        `Missing native permission translation: ${locale}:${key}`,
      );
    const directory = resolve(
      destination,
      "macos-permissions",
      `${locale}.lproj`,
    );
    await mkdir(directory, { recursive: true });
    await writeFile(
      resolve(directory, "InfoPlist.strings"),
      `"NSMicrophoneUsageDescription" = ${JSON.stringify(value)};\n`,
    );
    if (locale === "en")
      await updatePlist(
        resolve(destination, "Info.macos.plist"),
        value,
        "NSMicrophoneUsageDescription",
      );
  }
}

export async function generateAndroidAuthResources(
  destination = resolve(
    native,
    "../../crates/tauri-plugin-provider-platform/android/src/main/res",
  ),
  catalogs = resolve(native, "../../packages/localization/src/catalogs"),
) {
  for (const locale of ["en", "de"]) {
    const catalog = JSON.parse(
      await readFile(resolve(catalogs, `${locale}.native.json`), "utf8"),
    );
    const entries = ["channel", "title", "body", "cancel"].map((name) => {
      const key = `native.ai.authForeground.${name}`;
      const value = catalog[key];
      if (typeof value !== "string" || !value.trim())
        throw new Error(
          `Missing native notification translation: ${locale}:${key}`,
        );
      const escaped = xml(
        value
          .replaceAll("\\", "\\\\")
          .replaceAll("'", "\\'")
          .replaceAll('"', '\\"')
          .replaceAll("\n", "\\n"),
      );
      return `    <string name="situate_provider_auth_${name}" formatted="false">${escaped}</string>`;
    });
    const directory = resolve(
      destination,
      locale === "en" ? "values" : `values-${locale}`,
    );
    await mkdir(directory, { recursive: true });
    await writeFile(
      resolve(directory, "provider-auth.xml"),
      `<resources>\n${entries.join("\n")}\n</resources>\n`,
    );
  }
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const args = process.argv.slice(2);
  if (args[0] === "--macos" && args.length === 1) {
    await generateMacPermissions();
  } else if (args[0] === "--android" && args.length === 1) {
    await generateAndroidAuthResources();
  } else {
    if (args.length && (args.length !== 2 || args[0] !== "--plist")) {
      throw new Error(
        "Usage: generate-mobile-permissions.mjs [--macos | --android | --plist <generated-plist>]",
      );
    }
    await generateMobilePermissions(undefined, undefined, args[1]);
    if (args[1])
      await registerGoogleCallback(
        args[1],
        process.env.SITUATE_GOOGLE_IOS_TEST_CLIENT_ID,
      );
  }
}
