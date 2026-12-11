export const rolloutSteps = [
  "qualify",
  "rehearse",
  "stage",
  "prepare",
  "fence",
  "detach",
  "attach",
  "verifyCandidate",
  "route",
  "verifyPublic",
  "resume",
];

export async function rollOut(files, driver, gate) {
  await driver.preflight();
  const run = { completed: {} };
  for (const step of rolloutSteps) {
    if (step === "stage") {
      try {
        run.operationId = await gate.begin();
      } catch (error) {
        throw new Error(
          "Deployment stopped at open-deployment: GitHub did not confirm the gate.",
          { cause: error },
        );
      }
    }
    try {
      const evidence = await driver.perform(step, run, files);
      if (evidence == null) throw new Error("Missing verification result.");
      run.completed[step] = evidence;
    } catch (error) {
      throw new Error(`Deployment stopped at ${step}: ${error.message}`, {
        cause: error,
      });
    }
  }
  await driver.finish(run, files);
  await gate.succeed();
}
