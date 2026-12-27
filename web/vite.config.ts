import { readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { type Plugin } from 'vite';
import { defineConfig } from 'vitest/config';

/** The licences of the code that is in the built files, which has to travel with them. */
function licences(): Plugin {
  const texts = ['src/from-app/LICENSE', 'node_modules/svelte/LICENSE.md'];
  return {
    name: 'licences',
    generateBundle() {
      const source = texts.map((file) => readFileSync(new URL(file, import.meta.url), 'utf8')).join('\n---\n\n');
      this.emitFile({ type: 'asset', name: 'licenses.txt', source });
    },
  };
}

/** A gzip copy beside each file, which the server sends to who takes it: it compresses nothing itself. */
function compressed(): Plugin {
  return {
    name: 'compressed',
    enforce: 'post',
    generateBundle(_options, bundle) {
      for (const file of Object.values(bundle)) {
        const content = file.type === 'chunk' ? file.code : file.source;
        const packed = gzipSync(content, { level: 9 });
        if (packed.length < Buffer.byteLength(content)) {
          this.emitFile({ type: 'asset', fileName: `${file.fileName}.gz`, source: packed });
        }
      }
    },
  };
}

export default defineConfig({
  plugins: [svelte(), licences(), compressed()],
  build: {
    // The Content-Security-Policy allows no `data:` address and no inline script.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
  },
  test: { include: ['src/**/*.test.ts'] },
});
