#!/usr/bin/env node
const message =
  "This preview DNS command is retired. Manage the existing reboot CNAME in Hetzner.";
if (process.argv.length === 3 && ["--help", "-h"].includes(process.argv[2])) {
  console.log(message);
} else {
  console.error(message);
  process.exitCode = 1;
}
