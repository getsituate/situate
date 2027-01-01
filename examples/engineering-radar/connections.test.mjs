import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const plugins = new URL("./workspace/.situate/plugins/", import.meta.url);
const connections = [
  {
    id: "github",
    name: "GitHub",
    rpc: "listPullRequests",
    change(pulls) {
      pulls[0].minutes = 30;
    },
    corrupt(pulls) {
      delete pulls[1].ticket;
    },
  },
  {
    id: "jira",
    name: "Jira",
    rpc: "getSprint",
    change(sprint) {
      sprint.tickets[1].goal = false;
    },
    corrupt(sprint) {
      sprint.tickets[1].minutes = -1;
    },
  },
  {
    id: "slack",
    name: "Slack",
    rpc: "getMessages",
    change(messages) {
      messages.access = {
        granted: true,
        from: "Nora Reed",
        text: "You now have access to staging.",
        channel: "#platform · 08:40",
      };
    },
    corrupt(messages) {
      messages.access.granted = "yes";
    },
  },
  {
    id: "work-email",
    name: "Work Email",
    rpc: "getThread",
    change(thread) {
      thread.text = "The walkthrough has moved to Monday.";
    },
    corrupt(thread) {
      thread.from = " ";
    },
  },
  {
    id: "work-calendar",
    name: "Work Calendar",
    rpc: "listEvents",
    change(events) {
      events[0].end = "09:30";
    },
    corrupt(events) {
      events[1].start = events[1].end;
    },
  },
];

function readRecords(id) {
  return readFile(new URL(`${id}/data/records.json`, plugins), "utf8");
}

function localHost(text, revision) {
  return {
    data: {
      async read(path) {
        assert.equal(path, "records.json");
        return { text, revision };
      },
    },
  };
}

for (const { id, name, rpc, change, corrupt } of connections) {
  const code = new URL(`${id}/code/`, plugins);
  const { description, ...manifest } = JSON.parse(
    await readFile(new URL("plugin.json", code), "utf8"),
  );
  const { default: defineService } = await import(new URL("service.js", code));
  const text = await readRecords(id);

  test(`${name} exposes only ${rpc} and reads the current local revision`, async () => {
    assert.deepEqual(manifest, {
      schemaVersion: 3,
      kind: "connection",
      id,
      name,
      platforms: ["macos", "windows"],
      deviceSetup: false,
      serviceEntry: "service.js",
      exports: [rpc],
    });
    assert.match(description, /\S/);
    const service = await defineService({ pluginId: id });
    assert.deepEqual(Object.keys(service), ["exports"]);
    assert.deepEqual(Object.keys(service.exports), [rpc]);
    const invoke = service.exports[rpc];
    const value = JSON.parse(text);
    assert.doesNotMatch(text, /"(?:headline|draft|priority|schedule)"\s*:/);
    assert.deepEqual(await invoke({}, localHost(text, "r1")), {
      revision: "r1",
      value,
    });

    change(value);
    const updated = localHost(JSON.stringify(value), "r2");
    assert.deepEqual(await invoke({}, updated), { revision: "r2", value });
  });

  test(`${name} rejects missing, unreadable and malformed records`, async () => {
    const service = await defineService({ pluginId: id });
    const invoke = service.exports[rpc];
    const value = JSON.parse(text);
    change(value);
    await invoke({}, localHost(JSON.stringify(value), "r1"));

    const missing = new Error("Missing records.json");
    const data = {
      async read() {
        throw missing;
      },
    };
    await assert.rejects(invoke({}, { data }), missing);
    await assert.rejects(invoke({}, localHost(text, "")));
    await assert.rejects(invoke({}, localHost("{", "r2")), SyntaxError);
    await assert.rejects(invoke({}, localHost("{}", "r2")));
    corrupt(value);
    await assert.rejects(invoke({}, localHost(JSON.stringify(value), "r2")));
  });
}

test("Pull requests and sprint tickets have separate estimates and stable links", async () => {
  const pulls = JSON.parse(await readRecords("github"));
  const { tickets } = JSON.parse(await readRecords("jira"));
  assert.deepEqual(
    pulls.map(({ id, number, ticket, minutes }) => [
      id,
      number,
      ticket,
      minutes,
    ]),
    [
      ["migration", 482, "PAY-142", 15],
      ["telemetry", 489, "PAY-151", 15],
      ["login", 476, "AUTH-87", 20],
    ],
  );
  assert.deepEqual(
    tickets.map(({ id, minutes }) => [id, minutes]),
    [
      ["PAY-142", 120],
      ["PAY-151", 90],
      ["AUTH-87", 120],
      ["OPS-38", 90],
    ],
  );
  assert.equal(
    tickets.find(({ id }) => id === "AUTH-87").why,
    "Keep v1 available until mobile clients have moved to v2.",
  );
});
