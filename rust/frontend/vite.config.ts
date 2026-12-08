import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { fileURLToPath } from "node:url"
import { defineConfig } from "vite"

const path = (name: string) => fileURLToPath(new URL(name, import.meta.url))

export default defineConfig({
  base: "./",
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": path("./src") } },
  build: {
    rolldownOptions: {
      input: { chrome: path("./index.html"), manager: path("./manager.html"), tray: path("./tray.html") },
    },
  },
})
