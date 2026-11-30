import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { readPrivateDotenv } from "./private-dotenv.mjs";

const credentialNames = [
  "SITUATE_GOOGLE_TEST_CLIENT_ID",
  "SITUATE_GOOGLE_TEST_CLIENT_SECRET",
];

const legacyNames = [
  "SITUATE_GMAIL_TEST_CLIENT_ID",
  "SITUATE_GMAIL_TEST_CLIENT_SECRET",
];

function configuredPair(source, ignoreEmpty = false) {
  return [credentialNames, legacyNames].find((names) =>
    names.some(
      (name) =>
        Object.hasOwn(source, name) && (!ignoreEmpty || source[name] !== ""),
    ),
  );
}

export function googleBuildInputs(repository, environment = process.env) {
  // GitHub Actions supplies empty strings for variables and secrets that don't exist yet.
  const hosted = environment.GITHUB_ACTIONS === "true";
  const explicit = configuredPair(environment, hosted);
  const missing = (explicit ?? [...credentialNames, ...legacyNames]).filter(
    (name) => !Object.hasOwn(environment, name),
  );
  const local =
    !hosted && !environment.CI && missing.length
      ? readPrivateDotenv(join(repository, ".env"), missing)
      : {};
  const names = explicit ?? configuredPair(local) ?? credentialNames;
  return names.map((name) =>
    Object.hasOwn(environment, name) ? environment[name] : (local[name] ?? ""),
  );
}

export function requireGoogleBuildInputs(environment, releaseEnvironment) {
  const inputs = googleBuildInputs(undefined, { ...environment, CI: "true" });
  if (inputs.some((value) => !value?.trim())) {
    throw new Error(
      `Google sign-in configuration is required. In the ${releaseEnvironment} environment, set ${credentialNames[0]} as a variable and ${credentialNames[1]} as a secret.`,
    );
  }
  return inputs;
}

export async function withGoogleBuildInputs(scratch, inputs, build) {
  const input = join(scratch, "google-build-input.json");
  writeFileSync(input, JSON.stringify(inputs), { mode: 0o600, flag: "wx" });
  try {
    return await build({
      SITUATE_GOOGLE_BUILD_INPUT: input,
      // The compiler cache must not retain app credentials outside the build.
      ...(inputs.some(Boolean)
        ? { RUSTC_WRAPPER: "", RUSTC_WORKSPACE_WRAPPER: "" }
        : {}),
    });
  } finally {
    rmSync(input, { force: true });
  }
}

if (
  process.argv[1] &&
  pathToFileURL(process.argv[1]).href === import.meta.url
) {
  const repository = fileURLToPath(new URL("../../", import.meta.url));
  process.stdout.write(JSON.stringify(googleBuildInputs(repository)));
}
