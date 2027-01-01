const hasText = (field) => typeof field === "string" && field.trim() !== "";

async function listPullRequests(_, context) {
  const { text, revision } = await context.data.read("records.json");
  const value = JSON.parse(text);
  if (!hasText(revision) || !Array.isArray(value)) {
    throw new Error("Invalid pull request list.");
  }

  const ids = new Set();
  const numbers = new Set();
  for (const pr of value) {
    if (
      !pr ||
      ![
        pr.id,
        pr.title,
        pr.person,
        pr.ticket,
        pr.body,
        pr.location,
        pr.diff,
      ].every(hasText) ||
      !Number.isSafeInteger(pr.number) ||
      pr.number <= 0 ||
      !Number.isSafeInteger(pr.minutes) ||
      pr.minutes <= 0 ||
      ids.has(pr.id) ||
      numbers.has(pr.number)
    ) {
      throw new Error("Invalid or duplicate pull request.");
    }
    ids.add(pr.id);
    numbers.add(pr.number);
  }
  return { revision, value };
}

export default async function defineService() {
  return { exports: { listPullRequests } };
}
