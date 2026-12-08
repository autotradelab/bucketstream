import { fileURLToPath } from "node:url"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig, loadEnv } from "vite"

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), "")
  const proxy = { "/api": env.BUCKETSTREAM_API_TARGET || "http://127.0.0.1:8081" }
  return {
    plugins: [react(), tailwindcss()],
    server: { proxy },
    preview: { proxy },
    build: {
      rollupOptions: {
        input: {
          dashboard: fileURLToPath(new URL("./index.html", import.meta.url)),
          concept: fileURLToPath(new URL("./analytics-concept.html", import.meta.url)),
          licenses: fileURLToPath(new URL("./licenses.html", import.meta.url)),
        },
      },
    },
  }
})
