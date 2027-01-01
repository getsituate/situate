const hasText = (field) => typeof field === "string" && field.trim() !== "";

async function getSprint(_, context) {
  const { text, revision } = await context.data.read("records.json");
  const value = JSON.parse(text);
  if (
    !hasText(revision) ||
    !hasText(value?.goal) ||
    !hasText(value.yesterday) ||
    !Array.isArray(value.tickets)
  ) {
    throw new Error("Invalid sprint.");
  }

  const ids = new Set();
  for (const ticket of value.tickets) {
    if (
      !ticket ||
      ![ticket.id, ticket.title, ticket.why].every(hasText) ||
      typeof ticket.goal !== "boolean" ||
      !Number.isSafeInteger(ticket.minutes) ||
      ticket.minutes <= 0 ||
      ids.has(ticket.id)
    ) {
      throw new Error("Invalid or duplicate sprint ticket.");
    }
    ids.add(ticket.id);
  }
  return { revision, value };
}

export default async function defineService() {
  return { exports: { getSprint } };
}
