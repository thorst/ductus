import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath } from "node:url";

// `npm run dev` serves the UI with hot reload and sends /api to a running engine
// (DUCTUS_API_URL, default the engine's own default address).
const engine = process.env.DUCTUS_API_URL ?? "http://127.0.0.1:7700";
const extensions = process.env.DUCTUS_UI_EXTENSIONS || undefined;

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
      // A build's own console pages (src/extensions/types.ts): the official build names its module
      // (the Dockerfile's `ui` stage); the community edition's has none.
      "@extensions": extensions ?? fileURLToPath(new URL("./src/extensions/none.ts", import.meta.url)),
    },
    // That module lives outside this folder, where there's no node_modules: its imports of these
    // resolve here, so there's one React (two would break every hook).
    dedupe: ["react", "react-dom", "@tanstack/react-query", "@tanstack/react-router", "lucide-react"],
  },
  server: { proxy: { "/api": { target: engine, changeOrigin: false } } },
  build: {
    // The engine embeds dist/ (crates/ductus-runtime/build.rs); no source maps in the binary.
    outDir: "dist",
    sourcemap: false,
    // scripts/budget.mjs holds the real limit (gzipped, what's downloaded); this one counts raw bytes.
    chunkSizeWarningLimit: 1000,
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["src/test-setup.ts"],
  },
});
