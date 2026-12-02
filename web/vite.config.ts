import path from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"

const apiProxy = {
  "/api": { target: process.env.COORDINATOR_URL ?? "http://127.0.0.1:7420", ws: true },
}

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "./src") } },
  server: { proxy: apiProxy },
  preview: { proxy: apiProxy },
})
