const hasText = (field) => typeof field === "string" && field.trim() !== "";
const clock = /^(?:[01]\d|2[0-3]):[0-5]\d$/;

async function listEvents(_, context) {
  const { text, revision } = await context.data.read("records.json");
  const value = JSON.parse(text);
  if (!hasText(revision) || !Array.isArray(value)) {
    throw new Error("Invalid event list.");
  }

  const ids = new Set();
  for (const event of value) {
    if (
      !event ||
      ![event.id, event.title, event.agenda, event.start, event.end].every(
        hasText,
      ) ||
      !clock.test(event.start) ||
      !clock.test(event.end) ||
      event.start >= event.end ||
      !Array.isArray(event.people) ||
      !event.people.every(hasText) ||
      ids.has(event.id)
    ) {
      throw new Error("Invalid or duplicate calendar event.");
    }
    ids.add(event.id);
  }
  return { revision, value };
}

export default async function defineService() {
  return { exports: { listEvents } };
}
