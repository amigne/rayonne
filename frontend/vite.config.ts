import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig({
  plugins: [svelte()],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
  },
  server: {
    // Proxy des appels API vers le backend Axum en développement.
    proxy: {
      '/api': 'http://localhost:8080',
    },
  },
});
