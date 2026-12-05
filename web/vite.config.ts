import path from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"

const target = process.env.COORDINATOR_URL ?? "http://127.0.0.1:7420"
const apiProxy = {
  "/api": { target, ws: true },
  "/sessions": { target, ws: true },
  "/download/": { target },
}

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "./src") } },
  server: { proxy: apiProxy },
  preview: { proxy: apiProxy },
})
