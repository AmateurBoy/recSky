import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

// Tauri runs the dev server on a fixed port (tauri.conf.json devUrl) and loads dist/ in builds.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**', '**/e2e/**'] },
  },
  // WebKitGTK 2.4x on Ubuntu 22.04+
  build: { target: 'safari15', outDir: 'dist' },
})
