window.waitForSyncSmokePublication = async ({
  scope,
  listen,
  start,
  wait,
  readStatus,
  readDialog,
  report,
}) => {
  let published = false;
  const stop = await listen((payload) => {
    if (payload === scope) published = true;
  });
  try {
    await start();
    const seen = new Set();
    try {
      await wait(
        async () => {
          const { errorOpen, confirmationOpen, otherOpen } = readDialog();
          const dialog = errorOpen
            ? "error-dialog"
            : confirmationOpen
              ? "confirmation-open"
              : otherOpen
                ? "other-dialog"
                : "no-dialog";
          const category = `${published ? "published-event" : "waiting-event"}-${dialog}`;
          if (!seen.has(category)) {
            seen.add(category);
            await report(category);
          }
          if (errorOpen) throw new Error("First upload reported an error");
          return published && dialog === "no-dialog";
        },
        "First upload did not complete",
        { timeout: window.syncSmokeAging ? 420000 : 60000 },
      );
    } catch (error) {
      if (error?.name === "NativeSmokeTimeout") await report("wait-timeout");
      throw error;
    }

    // A nonblocking status read can still report pending while the journal is busy.
    let previous;
    await wait(
      async () => {
        let reply;
        try {
          reply = await readStatus();
        } catch {
          await report("status-read-failed");
          throw new Error("Could not read the publication status");
        }
        const status =
          reply?.kind !== "status"
            ? "unexpected"
            : reply.status === null
              ? "unavailable"
              : ["local", "pending", "published", "linked"].includes(
                    reply.status,
                  )
                ? reply.status
                : "unexpected";
        if (status !== previous) await report(`status-${status}`);
        previous = status;
        if (status === "pending") return false;
        if (status !== "published")
          throw new Error("First upload was not confirmed");
        return true;
      },
      "First upload was not confirmed",
      { timeout: 5000 },
    );
  } finally {
    await stop();
  }
};
