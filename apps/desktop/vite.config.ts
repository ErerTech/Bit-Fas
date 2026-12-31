import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Desktop host UI. Rendered inside the Tauri window; it never touches file
// contents, only paths and ids that Rust resolves.
//
// `BITFAST_DEV_HOST=0.0.0.0 npm run dev` exposes this dev server on the LAN so
// the window layout can be previewed in a browser on another machine. It is a
// development server only: without the Tauri runtime every `invoke` fails.
const devHost = process.env.BITFAST_DEV_HOST ?? '127.0.0.1';

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: devHost,
    // Vite blocks unknown Host headers by default; the preview proxy uses one.
    allowedHosts: true,
  },
  envPrefix: ['VITE_', 'TAURI_'],
  build: {
    outDir: 'dist/desktop',
    emptyOutDir: true,
    target: 'es2021',
    sourcemap: false,
  },
});
