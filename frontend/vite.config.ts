import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { noticesOfInterface } from './notices';
import { pdfjsAssets } from './pdfjs-assets';

// Shown in the footer, as `import.meta.env.VITE_APP_VERSION`. CI checks that
// `package.json` has the version of the `VERSION` file.
const pkg = JSON.parse(
  readFileSync(fileURLToPath(new URL('./package.json', import.meta.url)), 'utf-8'),
) as { version: string };

export default defineConfig({
  plugins: [svelte(), pdfjsAssets(), noticesOfInterface()],
  define: {
    'import.meta.env.VITE_APP_VERSION': JSON.stringify(pkg.version),
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
  },
  server: {
    // Sends the API calls to the server, in development.
    proxy: {
      '/api': 'http://localhost:8080',
    },
  },
});
