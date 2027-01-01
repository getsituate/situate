const hasText = (field) => typeof field === "string" && field.trim() !== "";
const clock = /^(?:[01]\d|2[0-3]):[0-5]\d$/;

function isMessage(message) {
  return [message?.from, message?.channel, message?.text].every(hasText);
}

async function getMessages(_, context) {
  const { text, revision } = await context.data.read("records.json");
  const value = JSON.parse(text);
  if (
    !hasText(revision) ||
    !isMessage(value?.review) ||
    !isMessage(value.question) ||
    !isMessage(value.maintenance)
  ) {
    throw new Error("Invalid Slack messages.");
  }

  const { maintenance, access } = value;
  if (
    ![maintenance.day, maintenance.start, maintenance.end].every(hasText) ||
    !clock.test(maintenance.start) ||
    !clock.test(maintenance.end) ||
    maintenance.start >= maintenance.end
  ) {
    throw new Error("Invalid maintenance window.");
  }
  if (
    access !== undefined &&
    (!isMessage(access) || typeof access.granted !== "boolean")
  ) {
    throw new Error("Invalid access confirmation.");
  }
  return { revision, value };
}

export default async function defineService() {
  return { exports: { getMessages } };
}
