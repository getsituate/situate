import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";
import { uiBoundary } from "../scripts/ui-boundary.mjs";
import { fileURLToPath } from "node:url";

const sourceRoots = [".", "../node_modules"].map((path) =>
  fileURLToPath(new URL(path, import.meta.url)),
);

export default defineConfig({
  plugins: [uiBoundary(sourceRoots), vue()],
  envDir: false,
  envPrefix: [],
  publicDir: false,
  build: {
    target: "es2022",
    assetsInlineLimit: 0,
    license: { fileName: "assets/licenses.txt" },
    rolldownOptions: {
      output: {
        assetFileNames: "assets/file-[hash][extname]",
        entryFileNames: "assets/index-[hash].js",
        chunkFileNames: "assets/chunk-[hash].js",
      },
    },
  },
  server: { host: "127.0.0.1", fs: { allow: sourceRoots } },
});
