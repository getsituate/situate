import { createHash, randomBytes } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { isIP } from "node:net";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { setTimeout as wait } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { childEnvironment, configuration } from "../../website/config.mjs";
import { rollOut, rolloutSteps } from "../continuous-rollout.mjs";
import {
  deploymentGate,
  deploymentRequestDiagnostic,
} from "../hosting-deployment.mjs";
import {
  discoverProduction,
  hetzner,
  MultipleProductionHostsError,
  productionHandoff,
} from "./hosting-inventory.mjs";
import { observeHost, observeHttps } from "./probe.mjs";
import { verifiedHostKey } from "./enrollment.mjs";

const repository = fileURLToPath(new URL("../../../", import.meta.url));
const systemPath = "/usr/bin:/bin:/usr/sbin:/sbin";
const domain = "getsituate.com";
const stateTool = "sudo -n /usr/local/lib/situate/state.sh";
const enrollUnits = "situate-enrollment.path situate-enrollment.service";
const backendTool = "sudo -n /usr/local/lib/situate/backend-host.py";
const hostingService = "situate-serving.service";
const id = /^[1-9][0-9]{0,14}$/;
const sha = /^[a-f0-9]{64}$/;
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const ensure = (condition, detail) => {
  if (!condition) throw new Error(detail);
};

function execute(
  command,
  args,
  {
    env = { ...childEnvironment(), PATH: systemPath },
    input,
    timeout = 120_000,
  } = {},
) {
  try {
    return execFileSync(command, args, {
      cwd: repository,
      env,
      input,
      timeout,
      encoding: "utf8",
      stdio: [input == null ? "ignore" : "pipe", "pipe", "pipe"],
      maxBuffer: 8 * 1024 * 1024,
    }).trim();
  } catch {
    throw new Error(
      `${command} failed; inspect live state before making further changes.`,
    );
  }
}

function keyFile(root, value, name) {
  ensure(
    typeof value === "string" && value.trim(),
    `Missing hosting ${name} SSH key.`,
  );
  const path = join(root, `${name}.key`);
  writeFileSync(path, `${value.trim()}\n`, { mode: 0o600, flag: "wx" });
  return path;
}

function git(...args) {
  return execute("/usr/bin/git", args);
}

function requireCurrentMain(revision) {
  const latest = git(
    "ls-remote",
    "https://github.com/getsituate/situate.git",
    "refs/heads/main",
  ).split(/\s+/)[0];
  ensure(
    latest === revision,
    "This is no longer the latest main revision. The newer workflow owns rollout selection.",
  );
}

async function retryObservation(observe, repeats = 18, interval = 5000) {
  for (let attempt = 0; attempt < repeats; attempt++) {
    try {
      return await observe();
    } catch (error) {
      if (attempt === repeats - 1) throw error;
      await wait(interval);
    }
  }
}

function qualifyImage(root, revision, token, event) {
  const path = join(root, "qualification.json");
  const builder = fileURLToPath(
    new URL("github-rehearsal.py", import.meta.url),
  );
  const result = spawnSync(
    "/usr/bin/python3",
    ["-B", builder, "qualify-production", path],
    {
      cwd: repository,
      env: {
        ...childEnvironment(),
        PATH: systemPath,
        ...event,
        HCLOUD_TOKEN: token,
        SITUATE_QUALIFICATION_NODE: process.execPath,
      },
      stdio: ["ignore", "inherit", "inherit"],
      timeout: 1_800_000,
    },
  );
  ensure(
    result.status === 0 && !result.error,
    "Image qualification failed; inspect the temporary Hetzner resources for this run.",
  );
  const bytes = readFileSync(path);
  const value = JSON.parse(bytes);
  ensure(
    value.sourceRevision === revision &&
      id.test(value.imageId) &&
      value.schemaVersion === 1 &&
      [
        "offlineBoot",
        "storageFence",
        "httpsAndRedirects",
        "publicationAndFailback",
        "independentRestore",
      ].every((check) => value.gates?.[check] === true),
    "Image qualification does not match the deployed revision.",
  );
  return { value, hash: hash(bytes) };
}

export function bootstrapData(operator, publisher, enrollment) {
  ensure(
    [operator, publisher].every((key) =>
      /^ssh-ed25519 [A-Za-z0-9+/]{68}$/.test(key),
    ) &&
      operator !== publisher &&
      /^[0-9a-f]{64}$/.test(enrollment),
    "Invalid bootstrap identities.",
  );
  const template = readFileSync(
    new URL("cloud-init.yaml.tmpl", import.meta.url),
    "utf8",
  );
  const values = {
    OPERATOR: operator,
    PUBLISHER: publisher,
    ENROLLMENT: enrollment,
  };
  return template.replace(
    /\b(OPERATOR|PUBLISHER|ENROLLMENT)_VALUE\b/g,
    (_, key) => JSON.stringify(values[key]),
  );
}

function liveDriver(root, revision, inventory, credentials, event, api) {
  const { host: previous } = inventory;
  const handoff = productionHandoff(api, previous);
  const token = credentials.env.HCLOUD_TOKEN;
  const operatorKey = credentials.operatorKey;
  const publisherKey = credentials.publisherKey;
  const ca = credentials.ca;
  const publicKey = execute("/usr/bin/ssh-keygen", ["-y", "-f", operatorKey])
    .split(/\s+/)
    .slice(0, 2)
    .join(" ");
  const publisherPublic = execute("/usr/bin/ssh-keygen", [
    "-y",
    "-f",
    publisherKey,
  ])
    .split(/\s+/)
    .slice(0, 2)
    .join(" ");
  ensure(
    inventory.publisherPublic === publisherPublic &&
      publicKey !== publisherPublic &&
      (!credentials.websiteKey ||
        ![publicKey, publisherPublic].includes(credentials.websiteKey)),
    "Publisher, operator and website identities must match the configured separate keys.",
  );
  const enrollment = randomBytes(32).toString("hex");
  const caPublic = execute("/usr/bin/ssh-keygen", ["-y", "-f", ca])
    .split(/\s+/)
    .slice(0, 2)
    .join(" ");
  const caHosts = join(root, "publisher-known-hosts");
  function ssh(
    host,
    command,
    {
      key = operatorKey,
      known = caHosts,
      principal = domain,
      login = "situate-ops",
      input,
    } = {},
  ) {
    ensure(isIP(host) === 4, "Invalid SSH destination.");
    return execute(
      "/usr/bin/ssh",
      [
        "-F",
        "/dev/null",
        "-o",
        "BatchMode=yes",
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        `UserKnownHostsFile=${known}`,
        "-o",
        "GlobalKnownHostsFile=/dev/null",
        "-o",
        `HostKeyAlias=${principal}`,
        "-o",
        "ConnectTimeout=10",
        "-i",
        key,
        `${login}@${host}`,
        command,
      ],
      { input, timeout: 300_000 },
    );
  }

  function verifyHttps(target, proof, peer, publicDns = false) {
    // The hosted runner may only have IPv4. Use the other verified host as
    // an independent IPv6 client, not the VM whose listener is being tested.
    const quote = (arg) => `'${arg.replaceAll("'", "'\\''")}'`;
    const requestV6 = (args, { capture }) => {
      const command = [
        "curl",
        "--disable",
        "--silent",
        "--show-error",
        "--fail",
        "--ipv6",
        "--noproxy",
        "*",
        "--proto",
        "=https",
        "--max-time",
        "180",
        ...args,
      ]
        .map(quote)
        .join(" ");
      const output = ssh(
        peer.ipv4,
        `bash -o pipefail -c ${quote(`${command} | ${capture ? "head -c 1048577 | base64 -w0" : "sha256sum"}`)}`,
      );
      if (!capture) return output.split(/\s+/)[0];
      const bytes = Buffer.from(output, "base64");
      ensure(
        bytes.length <= 1048576,
        "IPv6 probe exceeded its response limit.",
      );
      return bytes;
    };
    return observeHttps(
      { ...target, ...proof, public: publicDns },
      { requestV6 },
    );
  }

  async function enroll(candidate, token, files) {
    const key = await retryObservation(async () => {
      const response = await fetch(
        `http://${candidate.ipv4}/.well-known/situate-host-key`,
        { redirect: "error", signal: AbortSignal.timeout(3000) },
      );
      ensure(
        response.ok &&
          Number(response.headers.get("content-length")) > 0 &&
          Number(response.headers.get("content-length")) <= 1024,
        "Candidate has not published a bounded enrollment proof.",
      );
      const reader = response.body.getReader();
      const entries = [];
      let length = 0;
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        length += value.length;
        if (length > 1024) {
          await reader.cancel();
          throw new Error("Enrollment response exceeds its limit.");
        }
        entries.push(value);
      }
      return verifiedHostKey(
        JSON.parse(Buffer.concat(entries)),
        candidate.serverId,
        token,
      );
    }, 35);
    const pinned = join(files, "candidate-known-hosts");
    const publicFile = join(files, "candidate.pub");
    writeFileSync(pinned, `${candidate.ipv4} ${key}\n`, {
      mode: 0o600,
      flag: "wx",
      flush: true,
    });
    writeFileSync(publicFile, `${key}\n`, {
      mode: 0o600,
      flag: "wx",
      flush: true,
    });
    const remote = { known: pinned, principal: candidate.ipv4 };
    const run = (command, input) =>
      ssh(candidate.ipv4, command, { ...remote, input });
    run(`sudo -n /usr/local/lib/situate/verify-boot.sh ${revision}`);
    if (credentials.websiteKey)
      run(
        "sudo -n /usr/bin/python3 -I /usr/local/lib/situate/website_content.py install-key",
        `${credentials.websiteKey}\n`,
      );
    execute("/usr/bin/ssh-keygen", [
      "-q",
      "-s",
      ca,
      "-h",
      "-I",
      candidate.serverId,
      "-n",
      domain,
      "-V",
      "-5m:+52w",
      publicFile,
    ]);
    const certificate = readFileSync(join(files, "candidate-cert.pub"), "utf8");
    run("sudo -n tee /etc/ssh/situate-host-cert.pub >/dev/null", certificate);
    run(
      "sudo -n tee /etc/ssh/situate-host-cert.conf >/dev/null",
      "HostCertificate /etc/ssh/situate-host-cert.pub\n",
    );
    run(
      `sudo -n /usr/sbin/sshd -t && sudo -n systemctl reload ssh && sudo -n systemctl stop ${enrollUnits}`,
    );
    ssh(candidate.ipv4, "true");
    ssh(candidate.ipv4, "true", { key: publisherKey, login: "deploy" });
  }

  const replacement = replacementSteps({
    previous,
    revision,
    handoff,
    ssh,
    publisherKey,
    verifyHttps,
    observe: (host) => observeHost(host, { token }),
    approval: credentials.ingressApproval,
    event,
  });
  return {
    async preflight() {
      writeFileSync(caHosts, `@cert-authority ${domain} ${caPublic}\n`, {
        mode: 0o600,
        flag: "wx",
      });
    },
    async perform(step, j, files) {
      if (step === "rehearse") {
        const qualification = qualifyImage(files, revision, token, event);
        requireCurrentMain(revision);
        return qualification;
      }
      if (step === "stage") {
        const qualification = j.completed.rehearse;
        const candidate = await handoff.stage({
          revision,
          imageId: qualification.value.imageId,
          digest: qualification.hash,
          qualificationScope: `sit-prod-${event.GITHUB_RUN_ID}-${event.GITHUB_RUN_ATTEMPT}`,
          userData: bootstrapData(publicKey, publisherPublic, enrollment),
        });
        return { candidate };
      }
      if (step === "prepare") {
        const candidate = j.completed.stage.candidate;
        const hostOnly = { ...candidate };
        delete hostOnly.volumeId;
        delete hostOnly.backendVolumeId;
        await observeHost(hostOnly, { token });
        await enroll(candidate, enrollment, files);
        return { ready: true };
      }
      return replacement.perform(step, j);
    },
  };
}

class IngressApprovalError extends Error {}

function checkoutScope() {
  const read = (file) =>
    readFileSync(new URL(`../../backend/host/${file}`, import.meta.url));
  const separator = Buffer.alloc(1);
  return `sha256:${hash(
    Buffer.concat([
      read("Caddyfile"),
      separator,
      read("compose.yaml"),
      separator,
      read("sync.caddy"),
    ]),
  )}`;
}

export function replacementSteps({
  previous,
  revision,
  handoff,
  ssh,
  publisherKey,
  verifyHttps,
  observe,
  event,
  approval = "",
  expectedScope = checkoutScope(),
}) {
  const receiptPath = `/var/lib/situate-handoffs/${revision}.json`;
  const { backendVolumeId } = previous;
  let suspended;
  let suffix = "";

  function qualifyIngress() {
    ensure(backendVolumeId || !approval, "No backend to transition.");
    if (!backendVolumeId) return;
    const installed = ssh(previous.ipv4, `${backendTool} scope`);
    if (!approval && installed === expectedScope) return;
    if (
      event?.GITHUB_EVENT_NAME !== "workflow_dispatch" ||
      event.GITHUB_RUN_ATTEMPT !== "1" ||
      !/^sha256:[a-f0-9]{64}$/.test(installed) ||
      installed === expectedScope ||
      approval !== `admin-v1:${revision}:${installed}:${expectedScope}`
    )
      throw new IngressApprovalError("Unexpected backend ingress approval.");
    ssh(
      previous.ipv4,
      `${backendTool} verify-ingress ${backendVolumeId} ${expectedScope} ${approval}`,
    );
    suffix = ` ${approval}`;
  }

  return {
    async perform(step, j) {
      if (step === "qualify") {
        await observe(previous);
        ssh(previous.ipv4, `${stateTool} writable`);
        ssh(previous.ipv4, "true", { key: publisherKey, login: "deploy" });
        qualifyIngress();
        return { previous };
      }
      const candidate = j.completed.stage.candidate;
      const runNew = (command) => ssh(candidate.ipv4, command);
      const checkBackend = () => {
        if (backendVolumeId) runNew(`${backendTool} check ${backendVolumeId}`);
      };
      if (step === "fence") {
        await observe(previous);
        let scope;
        if (backendVolumeId) {
          scope = runNew(`${backendTool} scope${suffix}`);
          ensure(
            scope === expectedScope,
            "The replacement differs from the checked-out backend configuration.",
          );
          ssh(
            previous.ipv4,
            `${backendTool} fence ${backendVolumeId} ${scope}${suffix}`,
          );
        } else {
          ssh(previous.ipv4, `${stateTool} freeze`);
        }
        const evidence = ssh(previous.ipv4, `${stateTool} evidence`);
        const proof = JSON.parse(evidence);
        await verifyHttps(previous, proof, candidate, true);
        if (backendVolumeId) {
          suspended = ssh(
            previous.ipv4,
            `${backendTool} suspend ${backendVolumeId} ${scope} sha256:${hash(evidence)}${suffix}`,
          );
          ensure(sha.test(suspended), "Invalid backend suspension token.");
        }
        const receipt = JSON.stringify({
          schemaVersion: 1,
          backendSuspension: suspended,
          backendIngress: approval || undefined,
          operationId: j.operationId,
          previous,
          candidate,
          proof,
        });
        const input = `${receipt}\n`;
        for (const host of [previous, candidate]) {
          ssh(
            host.ipv4,
            `sudo -n install -d -m 0700 /var/lib/situate-handoffs && sudo -n sh -ec 'umask 077; set -C; cat > "${receiptPath}"; sync -f "${receiptPath}"'`,
            { input },
          );
        }
        ssh(
          previous.ipv4,
          `sudo -n systemctl stop ${hostingService} && ${stateTool} unmount && ${stateTool} fenced`,
        );
        return { proof, receiptHash: hash(input) };
      }
      if (
        ["detach", "verifyCandidate", "route", "resume", "retire"].includes(
          step,
        )
      ) {
        const digest = runNew(`sudo -n sha256sum ${receiptPath}`).split(
          /\s+/,
        )[0];
        ensure(
          digest === j.completed.fence.receiptHash,
          "The replacement does not hold the verified handoff receipt.",
        );
      }
      if (step === "detach") {
        ssh(previous.ipv4, `${stateTool} fenced`);
        return handoff.detach();
      }
      if (step === "attach") {
        ssh(previous.ipv4, `${stateTool} fenced`);
        return handoff.attach(candidate);
      }
      if (step === "verifyCandidate") {
        const proof = j.completed.fence.proof;
        ensure(
          [proof.siteSha256, proof.downloadSha256, proof.updateSha256].every(
            (digest) => sha.test(digest),
          ),
          "Invalid frozen state proof.",
        );
        runNew(
          `${stateTool} mount ${candidate.volumeId} && ${stateTool} bind ${proof.siteSha256} ${proof.downloadSha256} ${proof.updateSha256} && sudo -n systemctl start ${hostingService}`,
        );
        if (backendVolumeId) {
          ensure(sha.test(suspended), "Missing backend suspension token.");
          runNew(
            `${backendTool} resume ${backendVolumeId} ${suspended}${suffix}`,
          );
          checkBackend();
        }
        await verifyHttps(candidate, proof, previous);
        const privateStatus = ssh(
          candidate.ipv4,
          "curl -qfsS --noproxy '*' --max-time 10 --connect-to getsituate.com:443:127.0.0.1:24443 -o /dev/null -w '%{http_code}' https://getsituate.com/healthz",
          { key: publisherKey, login: "deploy" },
        );
        ensure(
          privateStatus.trim() === "204",
          "The candidate's private release qualification route is unavailable.",
        );
        return { volumeVerified: true, candidateHttpsVerified: true };
      }
      if (step === "route") {
        ssh(previous.ipv4, `${stateTool} fenced`);
        await verifyHttps(candidate, j.completed.fence.proof, previous);
        checkBackend();
        return handoff.route(candidate);
      }
      if (step === "verifyPublic") {
        await retryObservation(
          () => verifyHttps(candidate, j.completed.fence.proof, previous, true),
          33,
          30000,
        );
        ssh(candidate.ipv4, "true", { key: publisherKey, login: "deploy" });
        return { publicEndpointsVerified: true, publisherTargetVerified: true };
      }
      if (step === "resume") {
        await observe(candidate);
        checkBackend();
        await handoff.verify(candidate);
        ssh(previous.ipv4, `${stateTool} fenced`);
        runNew(`${stateTool} enable --confirm-publication`);
        runNew(`${stateTool} writable`);
        return j.completed.verifyPublic;
      }
      if (step === "retire") {
        ensure(
          j.completed.resume?.publicEndpointsVerified === true &&
            j.completed.resume.publisherTargetVerified === true,
          "The replacement has not passed public verification.",
        );
        const ids = [candidate.serverId, candidate.volumeId];
        if (backendVolumeId) ids.push(backendVolumeId);
        ensure(
          ids.every((value) => id.test(value)),
          "Invalid boot identity.",
        );
        const result = await handoff.retire(candidate, () => {
          ssh(previous.ipv4, `${stateTool} fenced`);
          checkBackend();
        });
        runNew(
          `sudo -n /usr/local/lib/situate/recover.py arm ${ids.join(" ")}`,
        );
        return result;
      }
      throw new Error("Unknown production rollout step.");
    },
  };
}

async function main() {
  const env = process.env;
  ensure(
    process.argv.length === 2 &&
      env.CI &&
      env.GITHUB_REPOSITORY === "getsituate/situate" &&
      ["push", "workflow_dispatch"].includes(env.GITHUB_EVENT_NAME) &&
      env.GITHUB_REF === "refs/heads/main",
    "Production deployment requires an authorized run on protected main.",
  );
  const revision = git("rev-parse", "HEAD");
  ensure(
    /^[a-f0-9]{40}$/.test(revision) && env.GITHUB_SHA === revision,
    "The checkout does not match the GitHub event.",
  );
  const gate = deploymentGate({
    token: env.GITHUB_TOKEN,
    revision,
    runId: env.GITHUB_RUN_ID,
  });
  if ((await gate.check()).ready) {
    console.log("The verified host already matches the hosting inputs.");
    return;
  }
  const directory = mkdtempSync(join(tmpdir(), "situate-hosting-"));
  try {
    await deploy(directory, env, revision, gate);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

async function deploy(root, env, revision, gate) {
  const { HCLOUD_TOKEN } = configuration(["HCLOUD_TOKEN"]);
  const api = hetzner(HCLOUD_TOKEN);
  const inventory = await discoverProduction(
    api,
    env.BACKEND_VOLUME_ID || undefined,
  );
  const websiteKey = env.WEBSITE_CONTENT_PUBLIC_KEY?.trim();
  ensure(
    (!websiteKey && env.WEBSITE_DEPLOY_ENABLED !== "true") ||
      /^ssh-ed25519 [A-Za-z0-9+/]{68}$/.test(websiteKey ?? ""),
    "Expected a dedicated Ed25519 website publication public key.",
  );
  const credentials = {
    websiteKey,
    ingressApproval: env.BACKEND_INGRESS_APPROVAL,
    env: { HCLOUD_TOKEN },
    operatorKey: keyFile(root, env.HOSTING_OPERATOR_KEY, "operator"),
  };
  requireCurrentMain(revision);
  const event = Object.fromEntries(
    [
      "GITHUB_REPOSITORY",
      "GITHUB_REF",
      "GITHUB_SHA",
      "GITHUB_EVENT_NAME",
      "GITHUB_RUN_ID",
      "GITHUB_RUN_ATTEMPT",
    ].map((name) => [name, env[name]]),
  );
  credentials.publisherKey = keyFile(
    root,
    env.HOSTING_PUBLISHER_KEY,
    "publisher",
  );
  credentials.ca = keyFile(root, env.HOSTING_HOST_CA_KEY, "host-ca");
  await rollOut(
    root,
    liveDriver(root, revision, inventory, credentials, event, api),
    gate,
  );
  console.log(
    "Production replacement verified and the previous server deleted.",
  );
}

export function deploymentDiagnostic(error) {
  if (
    error instanceof IngressApprovalError ||
    error?.cause instanceof IngressApprovalError
  )
    return "::error::Check the backend ingress scopes before staging. A route change requires a new manual run with approval for this revision and both scopes.";
  if (
    error instanceof MultipleProductionHostsError ||
    error?.cause instanceof MultipleProductionHostsError
  )
    return "::error::Hetzner reports multiple production hosts. Check the handoff receipt, DNS and volume ownership before reconciling the inventory.";
  return deploymentRequestDiagnostic(error);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    await main();
  } catch (error) {
    const step = ["open-deployment", ...rolloutSteps].find(
      (name) =>
        error instanceof Error &&
        error.message.startsWith(`Deployment stopped at ${name}:`),
    );
    console.error(
      step
        ? `Production deployment stopped at ${step}.`
        : "Production deployment stopped.",
    );
    const diagnostic = deploymentDiagnostic(error);
    if (diagnostic) console.error(diagnostic);
    console.error(
      "Inspect the GitHub deployment record, Hetzner and DNS before retrying or clearing the gate.",
    );
    process.exitCode = 1;
  }
}
