import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { pdfjsAssets } from './pdfjs-assets';

// Source de vérité unique de la version : le `package.json` du frontend.
// On l'expose au code client sous `import.meta.env.VITE_APP_VERSION`
// afin d'éviter toute valeur codée en dur dans les composants.
const pkg = JSON.parse(
  readFileSync(fileURLToPath(new URL('./package.json', import.meta.url)), 'utf-8'),
) as { version: string };

export default defineConfig({
  plugins: [svelte(), pdfjsAssets()],
  define: {
    'import.meta.env.VITE_APP_VERSION': JSON.stringify(pkg.version),
  },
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
