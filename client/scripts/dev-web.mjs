import { fileURLToPath } from "node:url";
import { createServer } from "vite";

// Vite's CLI locks the project even when each server gets its own port.
const server = await createServer({
  root: fileURLToPath(new URL("../app", import.meta.url)),
  server: { port: 0 },
});
await server.listen();
server.printUrls();
server.bindCLIShortcuts({ print: true });
