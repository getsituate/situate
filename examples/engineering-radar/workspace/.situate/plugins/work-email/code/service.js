async function getThread(_, context) {
  const { text, revision } = await context.data.read("records.json");
  const value = JSON.parse(text);
  if (
    ![revision, value?.from, value?.subject, value?.text, value?.time].every(
      (field) => typeof field === "string" && field.trim() !== "",
    )
  ) {
    throw new Error("Invalid email thread.");
  }
  return { revision, value };
}

export default async function defineService() {
  return { exports: { getThread } };
}
