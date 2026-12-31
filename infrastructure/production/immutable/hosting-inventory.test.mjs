import assert from "node:assert/strict";
import test from "node:test";
import { deploymentDiagnostic } from "./continuous-deploy.mjs";
import {
  discoverProduction,
  hetzner,
  productionHandoff,
} from "./hosting-inventory.mjs";

const previousRevision = "a".repeat(40);
const candidateRevision = "b".repeat(40);
const qualification = "9".repeat(64);
const managed = { application: "getsituate", environment: "production" };
const firewallId = 11538639;
const zoneId = 1500768;
const A = `zones/${zoneId}/rrsets/@/A`;
const AAAA = `zones/${zoneId}/rrsets/@/AAAA`;

function server(id, revision, { ipv4, network, imageId, protection = true }) {
  return {
    id,
    name: `getsituate-g${revision.slice(0, 15)}`,
    labels: {
      ...managed,
      source_revision: revision,
      qualification_a: qualification.slice(0, 32),
      qualification_b: qualification.slice(32),
    },
    status: "running",
    volumes: [],
    image: { id: imageId, type: "snapshot" },
    location: { name: "nbg1" },
    public_net: {
      ipv4: { ip: ipv4 },
      ipv6: { ip: network },
      firewalls: [{ id: firewallId, status: "applied" }],
    },
    protection: { delete: protection, rebuild: protection },
  };
}

function cloud(withBackend = false) {
  const writes = [];
  const routes = ["192.0.2.10", "2001:0db8:10:0000::1"];
  const hosts = [
    server(10, previousRevision, {
      ipv4: routes[0],
      network: "2001:db8:10::/64",
      imageId: 99,
    }),
  ];
  const volume = {
    id: 21,
    location: { name: "nbg1" },
    server: 10,
    labels: managed,
    name: "getsituate-publication-live",
    protection: { delete: true },
  };
  const backend = { ...volume, id: 22, name: "getsituate-backend-live" };
  const volumes = withBackend ? [backend, volume] : [volume];
  hosts[0].volumes = volumes.map(({ id }) => id);
  const data = { active: [], fail: null, wrongStage: false };
  const api = {
    async get(path) {
      if (path.endsWith("/actions?status=running&per_page=1"))
        return { actions: data.active };
      if (path === `zones/${zoneId}`)
        return {
          zone: {
            id: zoneId,
            name: "getsituate.com",
            labels: managed,
            protection: { delete: true },
          },
        };
      if (path === `firewalls/${firewallId}`)
        return {
          firewall: {
            id: firewallId,
            name: "getsituate-production",
            labels: managed,
            applied_to: (data.members?.(hosts) ?? hosts).map(({ id }) => ({
              type: "server",
              server: { id },
            })),
          },
        };
      if (path === "ssh_keys/118079158")
        return {
          ssh_key: {
            id: 118079158,
            name: "getsituate-production",
            labels: managed,
            public_key: `ssh-ed25519 ${"A".repeat(68)} publisher`,
          },
        };
      if (path === "servers?per_page=50") return { servers: hosts };
      if (path === "volumes?per_page=50") return { volumes };
      if (path === "servers/11") return { server: hosts[1] };
      if (path === "images/99")
        return {
          image: {
            id: 99,
            type: "snapshot",
            status: data.snapshot ?? "available",
          },
        };
      if (path === "images/100")
        return {
          image: {
            id: 100,
            type: "snapshot",
            status: "available",
            labels: { rehearsal: "sit-prod-11-1" },
          },
        };
      const index = [A, AAAA].indexOf(path);
      if (index >= 0)
        return {
          rrset: {
            name: "@",
            type: ["A", "AAAA"][index],
            records: [
              { value: routes[index], comment: "existing apex comment" },
            ],
          },
        };
      assert.fail(`Unexpected GET ${path}`);
    },
    async deleteServer(id) {
      writes.push([`DELETE servers/${id}`]);
      assert.equal(id, "10");
      if (!data.keepOld) hosts.shift();
    },
    async post(path, body) {
      writes.push([path, body]);
      if (path === data.fail) throw new Error("Unacknowledged mutation");
      if (path === "servers") {
        hosts.push(
          server(11, candidateRevision, {
            ipv4: "192.0.2.20",
            network: "2001:db8:20::/64",
            imageId: data.wrongStage ? 101 : 100,
            protection: false,
          }),
        );
        return { server: hosts[1] };
      }
      if (path === "servers/11/actions/change_protection")
        hosts[1].protection = body;
      else if (path === "servers/10/actions/change_protection") {
        assert.equal(
          body.delete,
          body.rebuild,
          "Hetzner couples both protections",
        );
        hosts[0].protection = { ...body };
        data.afterUnlock?.();
      } else if (path.startsWith("volumes/")) {
        const target = volumes.find(
          (v) =>
            path ===
            `volumes/${v.id}/actions/${body.server ? "attach" : "detach"}`,
        );
        target.server = body.server ?? null;
        for (const host of hosts) {
          host.volumes = volumes
            .filter((v) => v.server === host.id)
            .map((v) => v.id);
        }
        data.afterMove?.();
      } else if (path === `${A}/actions/set_records`)
        routes[0] = body.records[0].value;
      else if (path === `${AAAA}/actions/set_records`)
        routes[1] = body.records[0].value;
      else assert.fail(`Unexpected POST ${path}`);
    },
  };
  return { api, data, hosts, routes, volume, backend, volumes, writes };
}

const receipt = {
  revision: candidateRevision,
  imageId: "100",
  digest: qualification,
  qualificationScope: "sit-prod-11-1",
  userData: "synthetic bootstrap",
};

test("read-only discovery binds both apex addresses to the protected volume and host", async () => {
  const { api, data, routes, volume, writes } = cloud();
  const live = await discoverProduction(api);
  assert.equal(live.host.serverId, "10");
  assert.equal(live.host.volumeId, "21");
  assert.equal(live.host.ipv6, "2001:db8:10::1");
  volume.server = null;
  await assert.rejects(
    discoverProduction(api),
    /Expected one publication volume/,
  );
  volume.server = 10;
  routes[1] = "2001:db8:80::1";
  await assert.rejects(
    discoverProduction(api),
    /DNS does not point exclusively/,
  );
  data.active = [{ id: 44 }];
  await assert.rejects(discoverProduction(api), /action is still running/);
  assert.deepEqual(writes, []);
});

async function staged(withBackend = false, delay) {
  const fixture = cloud(withBackend);
  const { api } = fixture;
  const previous = (
    await discoverProduction(api, withBackend ? "22" : undefined)
  ).host;
  const handoff = productionHandoff(api, previous, { delay });
  const candidate = await handoff.stage(receipt);
  return { ...fixture, handoff, previous, candidate };
}

async function switched(withBackend = false, delay) {
  const fixture = await staged(withBackend, delay);
  const { handoff, candidate } = fixture;
  await handoff.detach();
  await handoff.attach(candidate);
  await handoff.route(candidate);
  await handoff.verify(candidate);
  return fixture;
}

test("a verified handoff deletes only the detached predecessor and leaves the next deployment ready", async () => {
  const { api, hosts, volume, writes, handoff, candidate } = await switched();
  const checks = [];
  await handoff.retire(candidate, () =>
    checks.push(hosts[0].protection.delete),
  );
  assert.deepEqual(checks, [true, false]);
  assert.deepEqual(
    writes.map(([path]) => path),
    [
      "servers",
      "servers/11/actions/change_protection",
      "volumes/21/actions/detach",
      "volumes/21/actions/attach",
      `${A}/actions/set_records`,
      `${AAAA}/actions/set_records`,
      "servers/10/actions/change_protection",
      "DELETE servers/10",
    ],
  );
  assert.equal(writes[0][1].image, "100");
  assert.equal(writes[0][1].user_data, "synthetic bootstrap");
  assert.deepEqual(writes[3][1], { server: 11, automount: false });
  assert.equal(writes[4][1].records[0].comment, "existing apex comment");
  assert.equal(volume.server, 11);
  assert.deepEqual(writes[6][1], { delete: false, rebuild: false });
  assert.equal(hosts[0].protection.delete, true);
  assert.deepEqual((await discoverProduction(api)).host, candidate);
});

test("a detached backend store cannot silently revert to publication-only hosting", async () => {
  const { api, backend, hosts, writes } = cloud(true);
  hosts[0].volumes = [21];
  backend.server = null;
  await assert.rejects(discoverProduction(api), /backend volume/);
  await assert.rejects(discoverProduction(api, "22"), /backend volume/);
  assert.deepEqual(writes, []);
});

test("only the configured, protected backend volume may accompany publication", async () => {
  await assert.rejects(discoverProduction(cloud().api, "22"));
  const { api, volumes, hosts } = cloud(true);
  for (const id of [undefined, "21", "23", "022", "22 ", "22;true"])
    await assert.rejects(discoverProduction(api, id));
  for (const change of [
    { server: null },
    { server: 20 },
    { protection: { delete: false } },
    { location: { name: "hel1" } },
    { labels: {} },
    { name: "foreign" },
  ]) {
    const fixture = cloud(true);
    Object.assign(fixture.backend, change);
    await assert.rejects(discoverProduction(fixture.api, "22"));
    assert.deepEqual(fixture.writes, []);
  }
  hosts[0].volumes.push(23);
  await assert.rejects(discoverProduction(api, "22"));
  volumes.push({ ...volumes[0], id: 23 });
  await assert.rejects(discoverProduction(api, "22"));
});

test("both volumes move without automount before DNS and survive retirement", async () => {
  const { api, handoff, previous, candidate, writes } = await switched(true);
  for (const host of [previous, candidate]) {
    assert.equal(host.volumeId, "21");
    assert.equal(host.backendVolumeId, "22");
  }
  assert.deepEqual(writes.slice(2, 6), [
    ["volumes/21/actions/detach", {}],
    ["volumes/22/actions/detach", {}],
    ["volumes/21/actions/attach", { server: 11, automount: false }],
    ["volumes/22/actions/attach", { server: 11, automount: false }],
  ]);
  await handoff.retire(candidate, () => {});
  assert.deepEqual((await discoverProduction(api, "22")).host, candidate);
});

test("interrupted transfers cannot advance, retry the partial step or start a fresh run", async () => {
  for (const action of ["detach", "attach"]) {
    const { api, data, handoff, candidate, writes } = await staged(true);
    if (action === "attach") await handoff.detach();
    data.fail = `volumes/22/actions/${action}`;
    await assert.rejects(handoff[action](candidate), /Unacknowledged/);
    const count = writes.length;
    await assert.rejects(handoff[action](candidate));
    await assert.rejects(handoff.route(candidate));
    await assert.rejects(
      discoverProduction(api, "22"),
      /one production generation/,
    );
    assert.equal(writes.length, count);
  }
});

test("stale ownership between operations blocks the next mutation", async () => {
  const partial = await staged(true);
  partial.data.afterMove = () => {
    partial.backend.server = null;
  };
  await assert.rejects(partial.handoff.detach());
  assert.equal(partial.writes.length, 3);

  const live = await switched(true);
  live.data.afterUnlock = () => {
    live.backend.server = null;
  };
  await assert.rejects(live.handoff.retire(live.candidate, () => {}));
  assert.equal(live.writes.at(-1)[0], "servers/10/actions/change_protection");
});

test("a fresh run cannot adopt a leftover host for deletion", async () => {
  const { api, previous, candidate, writes } = await switched();
  await assert.rejects(
    productionHandoff(api, previous).retire(candidate, () => {}),
    /staged by this handoff/,
  );
  await assert.rejects(discoverProduction(api), (error) => {
    const diagnostic = deploymentDiagnostic(error);
    assert.match(
      diagnostic,
      /^::error::Hetzner reports multiple production hosts/,
    );
    assert.match(diagnostic, /handoff receipt/);
    assert.equal(
      deploymentDiagnostic(new Error("stage", { cause: error })),
      diagnostic,
    );
    return true;
  });
  assert.equal(writes.length, 6);
});

test("unsafe retirement leaves the predecessor protected", async () => {
  for (const change of [
    ({ routes }) => (routes[1] = "2001:db8:10::1"),
    ({ volume }) => (volume.server = 10),
    ({ hosts }) => hosts[0].volumes.push(42),
    ({ hosts }) => (hosts[0].image.id = 42),
    ({ hosts }) => (hosts[1].protection.delete = false),
    ({ hosts }) => (hosts[1].protection.rebuild = false),
    ({ data }) => (data.snapshot = "unavailable"),
    ({ data }) => (data.active = [{ id: 42 }]),
  ]) {
    const fixture = await switched();
    change(fixture);
    const { handoff, candidate, writes } = fixture;
    await assert.rejects(handoff.retire(candidate, () => {}));
    assert.equal(writes.length, 6);
  }
  const { handoff, candidate, writes } = await switched();
  await assert.rejects(
    handoff.retire(candidate, () => {
      throw new Error("not fenced");
    }),
    /not fenced/,
  );
  assert.equal(writes.length, 6);
});

test("a change after removing protection stops deletion", async () => {
  const { handoff, candidate, data, hosts, writes } = await switched();
  data.afterUnlock = () => hosts[0].volumes.push(42);
  await assert.rejects(
    handoff.retire(candidate, () => {}),
    /attached volume/,
  );
  assert.equal(writes.length, 7);
});

test("retirement waits for the deleted predecessor to leave the firewall without repeating writes", async () => {
  let elapsed = 0;
  const { data, handoff, candidate, writes } = await switched(true, (ms) => {
    elapsed += ms;
  });
  data.members = (hosts) =>
    hosts.length === 1 && elapsed < 200_000 ? [{ id: 10 }, ...hosts] : hosts;
  const before = writes.length;
  assert.deepEqual(await handoff.retire(candidate, () => {}), {
    retired: true,
  });
  assert.equal(elapsed, 210_000);
  assert.deepEqual(
    writes.slice(before).map(([path]) => path),
    ["servers/10/actions/change_protection", "DELETE servers/10"],
  );
});

test("persistent or unrelated firewall members prevent retirement", async () => {
  for (const [ids, waits] of [
    [[11, 10], 20],
    [[11, 42], 0],
    [[10], 0],
    [[10, 10], 0],
    [[10, 11, 42], 0],
  ]) {
    let calls = 0;
    const { handoff, candidate, data } = await switched(false, () => calls++);
    data.members = (hosts) =>
      hosts.length === 1 ? ids.map((id) => ({ id })) : hosts;
    await assert.rejects(
      handoff.retire(candidate, () => {}),
      /firewall/,
    );
    assert.equal(calls, waits);
  }
});

test("a delayed firewall release requires a fresh check of the protected volumes", async () => {
  const { handoff, candidate, data, backend } = await switched(true, () => {
    backend.protection.delete = false;
    delete data.members;
  });
  data.members = (hosts) =>
    hosts.length === 1 ? [...hosts, { id: 10 }] : hosts;
  await assert.rejects(
    handoff.retire(candidate, () => {}),
    /protected production/,
  );
});

test("a deletion acknowledgement alone cannot confirm retirement", async () => {
  const { handoff, candidate, data, writes } = await switched();
  data.keepOld = true;
  await assert.rejects(
    handoff.retire(candidate, () => {}),
    /still lists the predecessor/,
  );
  assert.equal(writes.length, 8);
});

test("a divergent image, attachment or partial DNS switch cannot authorize the next step", async () => {
  const { api, data, routes, volume, writes } = cloud();
  const handoff = productionHandoff(api, (await discoverProduction(api)).host);
  await assert.rejects(
    handoff.attach({ serverId: "11" }),
    /staged by this handoff/,
  );
  assert.deepEqual(writes, []);
  const candidate = await handoff.stage(receipt);
  await handoff.detach();
  await handoff.attach(candidate);
  data.fail = `${AAAA}/actions/set_records`;
  await assert.rejects(handoff.route(candidate), /Unacknowledged mutation/);
  assert.equal(routes[0], candidate.ipv4);
  const before = writes.length;
  await assert.rejects(handoff.route(candidate), /old apex/);
  assert.equal(writes.length, before);
  await assert.rejects(handoff.verify(candidate), /do not agree/);
  assert.equal(volume.server, 11);
  const wrong = cloud();
  const wrongHandoff = productionHandoff(
    wrong.api,
    (await discoverProduction(wrong.api)).host,
  );
  wrong.data.wrongStage = true;
  await assert.rejects(
    wrongHandoff.stage(receipt),
    /does not match the reviewed image/,
  );
  assert.equal(wrong.writes.length, 2);
});

test("provider errors never retry a mutation and successful mutations wait for the exact action", async () => {
  const calls = [];
  const api = hetzner("sample-token", {
    delay: async () => {},
    fetchImpl: async (url, opts) => {
      calls.push([new URL(url).pathname, opts.method]);
      if (opts.method === "DELETE" && url.endsWith("/10"))
        return Response.json({ action: { id: 44 } });
      if (opts.method === "DELETE" || new URL(url).pathname.endsWith("/detach"))
        throw new Error("connection failed");
      if (opts.method === "POST")
        return Response.json({
          action: { id: 42 },
          next_actions: [{ id: 43 }],
        });
      const id = Number(url.split("/").at(-1));
      return Response.json({ action: { id, status: "success" } });
    },
  });
  await assert.rejects(
    api.post("volumes/21/actions/detach", {}),
    /no mutation was retried/,
  );
  await api.post("volumes/21/actions/attach", { server: 11 });
  await api.deleteServer("10");
  await assert.rejects(api.deleteServer("12"), /no mutation was retried/);
  assert.deepEqual(calls, [
    ["/v1/volumes/21/actions/detach", "POST"],
    ["/v1/volumes/21/actions/attach", "POST"],
    ["/v1/actions/42", "GET"],
    ["/v1/actions/43", "GET"],
    ["/v1/servers/10", "DELETE"],
    ["/v1/actions/44", "GET"],
    ["/v1/servers/12", "DELETE"],
  ]);
});
