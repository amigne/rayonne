import { cpSync, createReadStream, existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, normalize } from 'node:path';
import type { Plugin } from 'vite';

const root = dirname(createRequire(import.meta.url).resolve('pdfjs-dist/package.json'));
const folders = ['cmaps', 'iccs', 'standard_fonts', 'wasm'];

/**
 * Serves the files that PDF.js loads by itself when a document needs them:
 * character maps, fonts, colour profiles and image decoders.
 */
export function pdfjsAssets(): Plugin {
  let outDir = '';
  return {
    name: 'pdfjs-assets',
    configResolved(config) {
      outDir = join(config.root, config.build.outDir);
      if (config.build.outDir.startsWith('/')) outDir = config.build.outDir;
    },
    writeBundle() {
      for (const folder of folders) {
        // QuickJS runs the scripts of a PDF, which Rayonne does not allow.
        cpSync(join(root, folder), join(outDir, 'pdfjs', folder), {
          recursive: true,
          filter: (file) => !file.includes('quickjs'),
        });
      }
    },
    configureServer(server) {
      server.middlewares.use('/pdfjs', (request, response, next) => {
        const path = normalize(new URL(request.url ?? '/', 'http://localhost').pathname);
        const file = join(root, path);
        if (!folders.includes(path.split('/')[1]) || !existsSync(file)) return next();
        if (file.endsWith('.wasm')) response.setHeader('Content-Type', 'application/wasm');
        createReadStream(file).on('error', next).pipe(response);
      });
    },
  };
}
