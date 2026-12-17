// Reading a workspace binding can briefly contend with a write to its sync journal.
// Never repeat a mutation or treat an inactive session as a busy one.
export async function readSyncSetting<T>(
  current: () => boolean,
  read: () => Promise<T>,
): Promise<T | undefined> {
  for (const delay of [0, 100, 300, 600]) {
    if (delay)
      await new Promise<void>((resolve) => {
        setTimeout(resolve, delay);
      });
    if (!current()) return;
    try {
      return await read();
    } catch (cause) {
      if (
        cause !== "busy" &&
        (cause as { reason?: unknown } | null)?.reason !== "busy"
      )
        throw cause;
    }
  }
  throw "busy";
}
