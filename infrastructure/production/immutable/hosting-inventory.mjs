import { isIP } from "node:net";
import { isDeepStrictEqual } from "node:util";
import { setTimeout as sleep } from "node:timers/promises";

const domain = "getsituate.com";
const zoneId = 1500768;
const firewallId = 11538639;
const publisherKeyId = 118079158;
const labels = { application: "getsituate", environment: "production" };
const generationPattern = /^g[0-9a-f]{15}$/;
const sha = /^[0-9a-f]{40}$/;
const numeric = (value) => Number.isSafeInteger(value) && value > 0;

function require(value, message) {
  if (!value) throw new Error(message);
}

const v6Canonical = (value) => new URL(`http://[${value}]`).hostname;
const sameAddress = (actual, expected) =>
  actual === expected ||
  (isIP(actual) === 6 &&
    isIP(expected) === 6 &&
    v6Canonical(actual) === v6Canonical(expected));

export function hetzner(token, { fetchImpl = fetch, delay = sleep } = {}) {
  require(token?.trim(), "Set the Hetzner production credential.");
  async function request(method, path, body) {
    let response;
    try {
      response = await fetchImpl(`https://api.hetzner.cloud/v1/${path}`, {
        method,
        headers: {
          Authorization: `Bearer ${token}`,
          ...(body && { "Content-Type": "application/json" }),
        },
        body: body && JSON.stringify(body),
        redirect: "error",
        signal: AbortSignal.timeout(25_000),
      });
    } catch {
      throw new Error(
        `Hetzner ${method} ${path.split("?")[0]} did not respond; no mutation was retried.`,
      );
    }
    require(response.ok, `Hetzner ${method} ${path.split("?")[0]} returned HTTP ${response.status}.`);
    try {
      return await response.json();
    } catch {
      throw new Error(
        `Hetzner ${method} returned invalid JSON; inspect the operation before retrying.`,
      );
    }
  }
  async function waitAction(action) {
    require(numeric(
      action?.id,
    ), "Hetzner did not acknowledge a provider action.");
    for (let attempt = 0; attempt < 120; attempt++) {
      const { action: result } = await request("GET", `actions/${action.id}`);
      require(result?.id ===
        action.id, "Hetzner returned an unrelated action.");
      if (result.status === "success") return;
      require(result.status ===
        "running", `Hetzner action ${action.id} failed; inspect its outcome.`);
      await delay(2000);
    }
    throw new Error(
      `Hetzner action ${action.id} is unresolved; no mutation was retried.`,
    );
  }
  return {
    get: (path) => request("GET", path),
    async deleteServer(serverId) {
      require(/^[1-9][0-9]{0,14}$/.test(serverId), "Invalid server ID.");
      const result = await request("DELETE", `servers/${serverId}`);
      await waitAction(result.action);
    },
    async post(path, body) {
      const result = await request("POST", path, body);
      await waitAction(result.action);
      for (const action of result.next_actions ?? []) await waitAction(action);
      return result;
    },
  };
}

function managed(resource) {
  return Object.entries(labels).every(
    ([key, value]) => resource.labels?.[key] === value,
  );
}

function hostInfo(server, expectProtection = true) {
  const generation = server?.name?.slice("getsituate-".length);
  const ipv4 = server?.public_net?.ipv4?.ip;
  const subnet = /^([0-9a-f:]+::)\/64$/i.exec(
    server?.public_net?.ipv6?.ip ?? "",
  );
  const ipv6 = subnet ? `${subnet[1]}1` : "";
  require(numeric(server?.id) &&
    server.name === `getsituate-${generation}` &&
    generationPattern.test(generation) &&
    managed(server) &&
    server.status === "running" &&
    server.location?.name === "nbg1" &&
    server.image?.type === "snapshot" &&
    numeric(server.image.id) &&
    sha.test(server.labels.source_revision ?? "") &&
    generation === `g${server.labels.source_revision.slice(0, 15)}` &&
    /^[0-9a-f]{64}$/.test(
      `${server.labels.qualification_a}${server.labels.qualification_b}`,
    ) &&
    isIP(ipv4) === 4 &&
    isIP(ipv6) === 6 &&
    server.public_net.firewalls?.some(
      (entry) => entry.id === firewallId && entry.status === "applied",
    ) &&
    server.protection?.delete === expectProtection &&
    server.protection?.rebuild ===
      expectProtection, "Hetzner did not confirm the expected production host and protection settings.");
  return {
    generation,
    serverId: String(server.id),
    imageId: String(server.image.id),
    sourceRevision: server.labels.source_revision,
    ipv4,
    ipv6,
  };
}

const rrPath = (type) => `zones/${zoneId}/rrsets/@/${type}`;

async function dns(api) {
  const sets = await Promise.all(
    ["A", "AAAA"].map(async (type) => {
      const { rrset } = await api.get(rrPath(type));
      const record = rrset?.records?.[0];
      require(rrset?.name === "@" &&
        rrset.type === type &&
        rrset.records.length === 1 &&
        isIP(record?.value) ===
          (type === "A" ? 4 : 6), "Unexpected production apex record set.");
      return { type, record };
    }),
  );
  return sets;
}

function onHost(sets, host) {
  return (
    sameAddress(sets[0].record.value, host.ipv4) &&
    sameAddress(sets[1].record.value, host.ipv6)
  );
}

async function settled(api) {
  for (const kind of ["servers", "volumes", "zones", "firewalls"]) {
    const value = await api.get(`${kind}/actions?status=running&per_page=1`);
    require(Array.isArray(value.actions) &&
      !value.actions.length &&
      !value.meta?.pagination
        ?.next_page, "A Hetzner production action is still running; inspect it before continuing.");
  }
}

async function list(api, kind) {
  const value = await api.get(`${kind}?per_page=50`);
  require(Array.isArray(value[kind]) &&
    !value.meta?.pagination
      ?.next_page, `Unexpected production ${kind} inventory.`);
  return value[kind];
}

export class MultipleProductionHostsError extends Error {}

export function discoverProduction(api) {
  return readProduction(api);
}

async function readProduction(api, { retiring, absentId } = {}) {
  await settled(api);
  const [{ zone }, { firewall }, { ssh_key: key }, servers, volumes, sets] =
    await Promise.all([
      api.get(`zones/${zoneId}`),
      api.get(`firewalls/${firewallId}`),
      api.get(`ssh_keys/${publisherKeyId}`),
      list(api, "servers"),
      list(api, "volumes"),
      dns(api),
    ]);
  require(zone?.id === zoneId &&
    zone.name === domain &&
    zone.protection?.delete === true &&
    managed(zone) &&
    firewall?.id === firewallId &&
    firewall.name === "getsituate-production" &&
    managed(firewall) &&
    key?.id === publisherKeyId &&
    key.name === "getsituate-production" &&
    managed(key) &&
    /^ssh-ed25519 [A-Za-z0-9+/]{68}(?:\s|$)/.test(
      key.public_key ?? "",
    ), "Hetzner did not confirm the production zone, firewall and publisher key.");
  if (absentId)
    require(!servers.some(
      (server) => String(server.id) === absentId,
    ), "Hetzner still lists the predecessor after deletion.");
  if (retiring) {
    const { previous, expectProtection } = retiring;
    const old = servers.find((s) => String(s.id) === previous.serverId);
    require(isDeepStrictEqual(
      { ...hostInfo(old, expectProtection), volumeId: previous.volumeId },
      previous,
    ) &&
      Array.isArray(old.volumes) &&
      old.volumes.length === 0 &&
      volumes.every(
        ({ server }) =>
          server === null || (numeric(server) && server !== old.id),
      ) &&
      !sameAddress(sets[0].record.value, previous.ipv4) &&
      !sameAddress(
        sets[1].record.value,
        previous.ipv6,
      ), "The predecessor changed, has an attached volume or still serves an apex address.");
    const { image } = await api.get(`images/${previous.imageId}`);
    require(String(image?.id) === previous.imageId &&
      image.type === "snapshot" &&
      image.status ===
        "available", "The previous qualified snapshot is unavailable.");
  }
  const owned = servers.filter(
    (server) =>
      managed(server) && String(server.id) !== retiring?.previous.serverId,
  );
  if (owned.length > 1)
    throw new MultipleProductionHostsError(
      "Expected one production generation; reconcile or retire any predecessor before replacing the host.",
    );
  require(owned.length === 1, "No managed production host found.");
  const host = hostInfo(owned[0]);
  require(onHost(
    sets,
    host,
  ), "Production DNS does not point exclusively to the protected host.");
  const attached = volumes.filter(
    (volume) => volume.server === Number(host.serverId),
  );
  require(attached.length ===
    1, "Expected one publication volume on the production host.");
  const [volume] = attached;
  require(numeric(volume.id) &&
    managed(volume) &&
    volume.name.startsWith("getsituate-publication-") &&
    volume.protection?.delete ===
      true, "The production publication volume is not protected.");
  const members = firewall.applied_to;
  const expected = [Number(host.serverId)];
  if (retiring) expected.push(Number(retiring.previous.serverId));
  require(members?.length === expected.length &&
    expected.every((id) =>
      members.some(
        (member) => member.type === "server" && member.server?.id === id,
      ),
    ), "The production firewall has unexpected live members.");
  await settled(api);
  return {
    host: { ...host, volumeId: String(volume.id) },
    publisherPublic: key.public_key.split(/\s+/).slice(0, 2).join(" "),
  };
}

export function productionHandoff(api, previous) {
  let staged;
  async function liveVolume() {
    const { volume } = await api.get(`volumes/${previous.volumeId}`);
    require(volume?.id === Number(previous.volumeId) &&
      managed(volume) &&
      volume.protection?.delete ===
        true, "The protected production publication volume changed.");
    return volume.server === null ? null : String(volume.server);
  }
  async function unchangedOld(expectedOwner) {
    await settled(api);
    const [sets, owner] = await Promise.all([dns(api), liveVolume()]);
    require(owner === expectedOwner &&
      onHost(
        sets,
        previous,
      ), "Production volume attachment or DNS changed before the handoff.");
  }
  return {
    async stage({ revision, imageId, digest, userData, qualificationScope }) {
      require(sha.test(revision) &&
        /^[1-9][0-9]{0,14}$/.test(imageId) &&
        /^[0-9a-f]{64}$/.test(digest), "Invalid image qualification.");
      const live = await discoverProduction(api);
      require(JSON.stringify(live.host) ===
        JSON.stringify(
          previous,
        ), "The production generation changed before staging.");
      const generation = `g${revision.slice(0, 15)}`;
      require(generation !==
        previous.generation, "The new generation must have a different identity.");
      const { image } = await api.get(`images/${imageId}`);
      require(String(image?.id) === imageId &&
        image.type === "snapshot" &&
        image.status === "available" &&
        /^sit-prod-[1-9][0-9]{0,15}-[1-9][0-9]{0,2}$/.test(
          qualificationScope,
        ) &&
        image.labels?.rehearsal ===
          qualificationScope, "Unexpected qualified image inventory.");
      const { server } = await api.post("servers", {
        name: `getsituate-${generation}`,
        server_type: "cx23",
        location: "nbg1",
        image: imageId,
        firewalls: [{ firewall: firewallId }],
        user_data: userData,
        start_after_create: true,
        labels: {
          ...labels,
          managed_by: "situate",
          source_revision: revision,
          qualification_a: digest.slice(0, 32),
          qualification_b: digest.slice(32),
        },
      });
      require(numeric(server?.id) &&
        server.name === `getsituate-${generation}` &&
        String(server.id) !==
          previous.serverId, "Hetzner did not acknowledge the intended staged server.");
      await api.post(`servers/${server.id}/actions/change_protection`, {
        delete: true,
        rebuild: true,
      });
      const checked = hostInfo((await api.get(`servers/${server.id}`)).server);
      require(checked.imageId === imageId &&
        checked.sourceRevision === revision &&
        checked.generation ===
          generation, "The staged host does not match the reviewed image.");
      await unchangedOld(previous.serverId);
      staged = { ...checked, volumeId: previous.volumeId };
      return { ...staged };
    },
    async detach() {
      await unchangedOld(previous.serverId);
      await api.post(`volumes/${previous.volumeId}/actions/detach`, {});
      await unchangedOld(null);
      return { volumeDetached: true };
    },
    async attach(candidate) {
      await unchangedOld(null);
      await api.post(`volumes/${previous.volumeId}/actions/attach`, {
        server: Number(candidate.serverId),
        automount: false,
      });
      await unchangedOld(candidate.serverId);
      return { attached: true };
    },
    async route(candidate) {
      await settled(api);
      const [old, owner] = await Promise.all([dns(api), liveVolume()]);
      require(owner === candidate.serverId &&
        onHost(
          old,
          previous,
        ), "Expected the candidate volume and the old apex before switching DNS.");
      const addresses = [candidate.ipv4, candidate.ipv6];
      for (const [index, type] of ["A", "AAAA"].entries()) {
        const before = await dns(api);
        require((await liveVolume()) === candidate.serverId &&
          before.every(({ record }, i) =>
            sameAddress(
              record.value,
              i < index ? addresses[i] : old[i].record.value,
            ),
          ), "Production changed during the DNS handoff.");
        await api.post(`${rrPath(type)}/actions/set_records`, {
          records: [
            {
              value: addresses[index],
              ...(before[index].record.comment != null && {
                comment: before[index].record.comment,
              }),
            },
          ],
        });
        require(sameAddress(
          (await dns(api))[index].record.value,
          addresses[index],
        ), "Hetzner did not confirm the apex record update.");
      }
      return { routed: true };
    },
    async retire(candidate, checkFenced) {
      require(staged &&
        isDeepStrictEqual(candidate, staged) &&
        candidate.serverId !==
          previous.serverId, "Retirement requires the replacement staged by this handoff.");
      async function check(expectProtection) {
        const live = await readProduction(api, {
          retiring: { previous, expectProtection },
        });
        require(isDeepStrictEqual(
          live.host,
          staged,
        ), "The serving host changed before retirement.");
        await checkFenced();
      }
      await check(true);
      await api.post(`servers/${previous.serverId}/actions/change_protection`, {
        delete: false,
        rebuild: false,
      });
      await check(false);
      await api.deleteServer(previous.serverId);
      const live = await readProduction(api, { absentId: previous.serverId });
      require(isDeepStrictEqual(
        live.host,
        staged,
      ), "The remaining host does not match the verified replacement.");
      return { retired: true };
    },
    async verify(candidate) {
      await settled(api);
      require((await liveVolume()) === candidate.serverId &&
        onHost(
          await dns(api),
          candidate,
        ), "The production attachment and DNS do not agree after cutover.");
    },
  };
}
