// Once before the tests: builds the server they drive (`crates/khairan-server/tests/browser_server.rs`)
// and notes where it is.

import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export default function build(): void {
  // Without them the server says on every page that they were not built, and each test waits in vain.
  if (!existsSync(new URL('../dist/index.html', import.meta.url))) {
    const missing = new Error('The pages are not built: run `npm run build` in web/ first, or `npm run test:e2e`, which does both.');
    missing.stack = missing.message;
    throw missing;
  }
  const manifest = fileURLToPath(new URL('../../Cargo.toml', import.meta.url));
  const said = execFileSync(
    'cargo',
    ['test', '--locked', '--no-run', '--manifest-path', manifest, '--package', 'khairan-server', '--test', 'browser_server', '--message-format=json'],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 64 * 1024 * 1024 },
  );
  const binary = said
    .split('\n')
    .filter((line) => line.startsWith('{'))
    .map((line) => JSON.parse(line) as { executable?: string | null; target?: { name: string } })
    .find((message) => message.target?.name === 'browser_server' && message.executable)?.executable;
  if (!binary) throw new Error('cargo did not say where the test server is');
  process.env.BROWSER_SERVER = binary;
}
