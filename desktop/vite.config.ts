import { resolve } from 'node:path'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// The UI is plain web content: Vite bundles it into dist/, which the native shell (src-tauri)
// embeds in release builds; `npm run dev` serves it from here with hot reload.
// ODEX_OUT lets parallel builds use separate output dirs.
const out = process.env.ODEX_OUT || 'dist'

export default defineConfig({
  root: resolve(__dirname, 'renderer'),
  // relative asset URLs, so the bundle works from any origin the shell serves it on
  base: './',
  resolve: { alias: { '@shared': resolve(__dirname, 'shared-types/src'), '@': resolve(__dirname, 'renderer/src') } },
  plugins: [react()],
  clearScreen: false,
  server: { port: 5173, strictPort: true, host: 'localhost' },
  build: {
    outDir: resolve(__dirname, out),
    emptyOutDir: true,
    target: 'chrome120',
    rollupOptions: { input: resolve(__dirname, 'renderer/index.html') },
  },
})
