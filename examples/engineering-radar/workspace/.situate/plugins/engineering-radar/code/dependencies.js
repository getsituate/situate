const handbook = "engineering-handbook";

function requireResult(valid) {
  if (!valid) throw new Error("Could not verify the morning records.");
}

async function connection(invoke, id, operation) {
  const { revision, value } = await invoke(id, operation, {});
  requireResult(typeof revision === "string" && revision && value != null);
  return { revision, value };
}

function cutoff(text) {
  const sections = text
    .split(/^## /m)
    .filter((part) => part.startsWith("Decision\n"));
  if (sections.length !== 1) return null;
  const line = sections[0].slice("Decision\n".length).trim();
  const match =
    /^Keep the old sign-in endpoint available through ([A-Z][a-z]+ \d{1,2})\.$/.exec(
      line,
    );
  if (!match) return null;
  const deadline = match[1];
  const date = new Date(`${deadline}, 2026`);
  if (
    Number.isNaN(date.getTime()) ||
    date.toLocaleDateString("en-US", { month: "long", day: "numeric" }) !==
      deadline
  )
    return null;
  return { text: line, deadline };
}

async function signInDecision(invoke) {
  const descriptor = await invoke(handbook, "documentSourceDescribe", {});
  const { source, scope, capabilities, limits } = descriptor;
  requireResult(
    descriptor.version === 1 &&
      source.pluginId === handbook &&
      source.instanceId &&
      scope.id &&
      capabilities.list &&
      capabilities.content &&
      limits.maxItems >= 3 &&
      limits.maxTextChars >= 2000,
  );
  const matches = (owner) =>
    owner?.pluginId === handbook && owner.instanceId === source.instanceId;
  function verify(result, operation) {
    // A missing file leaves a partial list. A truncated document cannot establish a cutoff.
    const partialList =
      operation === "list" &&
      result.status === "partial" &&
      result.reason === "source-partial" &&
      result.truncated === true &&
      !result.next;
    requireResult(
      result.version === 1 &&
        matches(result.source) &&
        result.scopeId === scope.id &&
        result.operation === operation &&
        (partialList || (result.status === "ok" && result.truncated === false)),
    );
  }
  const list = await invoke(handbook, "documentSourceList", { limit: 3 });
  verify(list, "list");
  requireResult(Array.isArray(list.items) && list.items.length <= 3);
  const decisions = list.items.filter(({ ref }) => ref.id === "ADR-017");
  if (!decisions.length) return { revision: null, value: null };
  requireResult(decisions.length === 1);
  const { ref, title } = decisions[0];
  requireResult(
    matches(ref.source) &&
      ref.identity === "stable" &&
      ref.revision &&
      title.startsWith("ADR-017: "),
  );
  const content = await invoke(handbook, "documentSourceContent", {
    ref,
    maxChars: 2000,
  });
  verify(content, "content");
  const original = content.provenance.ref;
  requireResult(
    content.provenance.kind === "source-text" &&
      matches(original.source) &&
      original.id === ref.id &&
      original.identity === ref.identity &&
      original.revision === ref.revision &&
      typeof content.text === "string" &&
      content.text.length <= 2000,
  );
  const agreement = cutoff(content.text.replaceAll("\r\n", "\n"));
  return {
    revision: [source.instanceId, scope.id, ref.id, ref.revision],
    value: agreement && {
      label: `${descriptor.label} · ${title}`,
      ...agreement,
    },
  };
}

export async function readDependencies({ invoke }) {
  const [github, jira, slack, mail, calendar, decision] = await Promise.all([
    connection(invoke, "github", "listPullRequests"),
    connection(invoke, "jira", "getSprint"),
    connection(invoke, "slack", "getMessages"),
    connection(invoke, "work-email", "getThread"),
    connection(invoke, "work-calendar", "listEvents"),
    signInDecision(invoke),
  ]);
  const records = { github, jira, slack, mail, calendar, decision };
  return {
    revisions: Object.values(records).map((entry) => entry.revision),
    input: Object.fromEntries(
      Object.entries(records).map(([key, entry]) => [key, entry.value]),
    ),
  };
}
