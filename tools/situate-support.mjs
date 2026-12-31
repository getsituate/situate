import { parseArgs } from "node:util";
import { readPrivateDotenv } from "../client/scripts/private-dotenv.mjs";

const origin = "https://admin.getsituate.com";
const tokenName = "SITUATE_SUPPORT_TOKEN";
const cursor = /^[A-Za-z0-9_-]{32}$/;
const usage = `Usage: node tools/situate-support.mjs reports show UUID
       node tools/situate-support.mjs reports list [--since 7d] [--platform macos|windows|ios] [--after=CURSOR]`;

class SupportError extends Error {}

function readToken(env, file) {
  let token = env[tokenName];
  if (!Object.hasOwn(env, tokenName) && !env.CI) {
    try {
      token = readPrivateDotenv(file, [tokenName])[tokenName];
    } catch {
      throw new SupportError(
        "Cannot read the repository-root .env. Check ownership and mode 0600.",
      );
    }
  }
  if (!/^sreport_[0-9a-f]{64}$/.test(token ?? ""))
    throw new SupportError(
      `Set ${tokenName} to a report token from Situate Support.`,
    );
  return token;
}

function command(args) {
  if (args[0] !== "reports") throw new SupportError(usage);
  if (
    args[1] === "show" &&
    args.length === 3 &&
    /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(args[2])
  )
    return { id: args[2].toLowerCase() };
  if (args[1] !== "list") throw new SupportError(usage);
  let values;
  try {
    ({ values } = parseArgs({
      args: args.slice(2),
      options: {
        since: { type: "string" },
        platform: { type: "string" },
        after: { type: "string" },
      },
    }));
  } catch {
    throw new SupportError(usage);
  }
  const { after, since, platform } = values;
  if (
    (after !== undefined && !cursor.test(after)) ||
    (since !== undefined && !/^(?:[1-9]|[12][0-9]|30)d$/.test(since)) ||
    (platform !== undefined && !["macos", "windows", "ios"].includes(platform))
  )
    throw new SupportError(usage);
  return values;
}

async function readJson(response) {
  const chunks = [];
  let size = 0;
  for await (const chunk of response.body) {
    size += chunk.length;
    if (size > 256 * 1024)
      throw new SupportError("Support response too large.");
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

export async function reports(
  args,
  {
    env = process.env,
    file = new URL("../.env", import.meta.url),
    send = fetch,
  } = {},
) {
  const { id, after, platform, since } = command(args);
  const token = readToken(env, file);
  const response = await send(`${origin}/api/${id ? "report" : "reports"}`, {
    method: "POST",
    redirect: "error",
    cache: "no-store",
    credentials: "omit",
    signal: AbortSignal.timeout(15000),
    headers: {
      Authorization: `Bearer ${token}`,
      Origin: origin,
      "Content-Type": "application/json",
      "X-Situate-CSRF": "1",
    },
    body: JSON.stringify(id ? { id } : { after: after ?? null }),
  });
  if (response.status !== 200)
    throw new SupportError(`Support API: HTTP ${response.status}.`);
  const data = await readJson(response);
  if (id) {
    if (data?.id !== id || !data.details || typeof data.details !== "object")
      throw new SupportError("Invalid report response.");
    return data;
  }
  if (
    !Array.isArray(data?.items) ||
    (data.next !== null && !cursor.test(data.next))
  )
    throw new SupportError("Invalid report list.");
  const cutoff = since ? Date.now() - parseInt(since, 10) * 86400000 : 0;
  const items = [];
  for (const item of data.items) {
    if (item.receivedAt < cutoff) return { items, next: null };
    if (!platform || item.platform === platform) items.push(item);
  }
  return { items, next: data.next };
}

if (import.meta.main) {
  try {
    console.log(JSON.stringify(await reports(process.argv.slice(2))));
  } catch (error) {
    console.error(
      error instanceof SupportError
        ? error.message
        : "Could not read the support response.",
    );
    process.exitCode = 1;
  }
}
