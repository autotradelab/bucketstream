import { fileURLToPath } from "node:url"
import { defineConfig } from "vite"

export default defineConfig({
  publicDir: false,
  build: {
    target: "es2020",
    outDir: "public",
    emptyOutDir: false,
    minify: "esbuild",
    lib: {
      entry: fileURLToPath(new URL("./tracker/src/index.ts", import.meta.url)),
      name: "BucketstreamTracker",
      formats: ["iife"],
      fileName: () => "tracker.js",
    },
    rollupOptions: {
      output: {
        banner: "/*! Generated from web/tracker/src. Run pnpm --dir web run build:tracker. */",
      },
    },
  },
})
