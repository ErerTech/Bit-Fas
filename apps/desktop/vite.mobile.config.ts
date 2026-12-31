import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const here = fileURLToPath(new URL('.', import.meta.url));

// Phone web client. Output goes straight into the Rust server crate, which
// embeds it with `include_dir!` and serves it from the LAN address only.
export default defineConfig({
  root: resolve(here, 'mobile'),
  base: '/',
  plugins: [react()],
  build: {
    outDir: resolve(here, '../../crates/bitfast-server/mobile-web'),
    emptyOutDir: true,
    // Phones in the field are often a few OS versions behind.
    target: 'es2019',
    sourcemap: false,
    assetsInlineLimit: 0,
    rollupOptions: {
      output: {
        entryFileNames: 'assets/[name]-[hash].js',
        chunkFileNames: 'assets/[name]-[hash].js',
        assetFileNames: 'assets/[name]-[hash][extname]',
      },
    },
  },
});
