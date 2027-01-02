export function childEnvironment(environment = process.env) {
  return Object.fromEntries(
    ["PATH", "HOME", "USER", "LOGNAME", "TMPDIR", "SystemRoot"]
      .filter((name) => environment[name] !== undefined)
      .map((name) => [name, environment[name]]),
  );
}
