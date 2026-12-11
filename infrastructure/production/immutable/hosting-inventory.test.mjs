import assert from "node:assert/strict";
import test from "node:test";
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

function cloud() {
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
    server: 10,
    labels: managed,
    name: "getsituate-publication-live",
    protection: { delete: true },
  };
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
            applied_to: hosts.map(({ id }) => ({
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
      if (path === "volumes?per_page=50") return { volumes: [volume] };
      if (path === "volumes/21") return { volume };
      if (path === "servers/11") return { server: hosts[1] };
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
      else if (path === "volumes/21/actions/detach") volume.server = null;
      else if (path === "volumes/21/actions/attach")
        volume.server = body.server;
      else if (path === `${A}/actions/set_records`)
        routes[0] = body.records[0].value;
      else if (path === `${AAAA}/actions/set_records`)
        routes[1] = body.records[0].value;
      else assert.fail(`Unexpected POST ${path}`);
    },
  };
  return { api, data, hosts, routes, volume, writes };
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

test("handoff stages and protects only the qualified replacement, moves only the publication volume and updates only the apex", async () => {
  const { api, hosts, volume, writes } = cloud();
  const handoff = productionHandoff(api, (await discoverProduction(api)).host);
  const candidate = await handoff.stage(receipt);
  await handoff.detach();
  await handoff.attach(candidate);
  await handoff.route(candidate);
  await handoff.verify(candidate);
  assert.deepEqual(
    writes.map(([path]) => path),
    [
      "servers",
      "servers/11/actions/change_protection",
      "volumes/21/actions/detach",
      "volumes/21/actions/attach",
      `${A}/actions/set_records`,
      `${AAAA}/actions/set_records`,
    ],
  );
  assert.equal(writes[0][1].image, "100");
  assert.equal(writes[0][1].user_data, "synthetic bootstrap");
  assert.deepEqual(writes[3][1], { server: 11, automount: false });
  assert.equal(writes[4][1].records[0].comment, "existing apex comment");
  assert.equal(volume.server, 11);
  assert.equal(hosts[0].protection.delete, true);
  await assert.rejects(
    discoverProduction(api),
    /reconcile or retire any predecessor/,
  );
});

test("a divergent image, attachment or partial DNS switch cannot authorize the next step", async () => {
  const { api, data, routes, volume, writes } = cloud();
  const handoff = productionHandoff(api, (await discoverProduction(api)).host);
  await assert.rejects(handoff.attach({ serverId: "11" }), /changed before/);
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
      if (new URL(url).pathname.endsWith("/detach"))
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
  assert.deepEqual(calls, [
    ["/v1/volumes/21/actions/detach", "POST"],
    ["/v1/volumes/21/actions/attach", "POST"],
    ["/v1/actions/42", "GET"],
    ["/v1/actions/43", "GET"],
  ]);
});
