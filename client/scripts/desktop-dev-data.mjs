import { lstat, mkdir, readdir, realpath } from "node:fs/promises";
import { dirname, join } from "node:path";

async function rejectSymlinks(directory) {
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isSymbolicLink())
      throw new Error(`Unsafe desktop development data symlink: ${path}`);
    if (entry.isDirectory()) await rejectSymlinks(path);
  }
}

export function isDesktopProfile(profile) {
  return (
    profile === "primary" ||
    profile === "secondary" ||
    (typeof profile === "string" &&
      /^client-(?:[3-9]|[1-9][0-9]+)$/u.test(profile))
  );
}

async function privateDirectory(directory) {
  try {
    await mkdir(directory, { mode: 0o700 });
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
  }
  const stat = await lstat(directory);
  if (!stat.isDirectory() || stat.isSymbolicLink())
    throw new Error(`Unsafe desktop development data directory: ${directory}`);
  return directory;
}

export async function desktopDevDataRoot(appRoot, profile) {
  const client = dirname(await realpath(appRoot));
  if (profile !== undefined && !isDesktopProfile(profile))
    throw new Error("Invalid desktop profile.");
  const root = await privateDirectory(
    join(client, profile ? ".desktop-sync-dev-data" : ".desktop-dev-data"),
  );
  const directory = profile
    ? await privateDirectory(join(root, profile))
    : root;
  await rejectSymlinks(directory);
  return directory;
}
