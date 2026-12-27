// The real server, on a loopback port the system chose, with a data directory of its own under the
// build directory: the server refuses one under a world-writable directory. Its identity provider is
// made up and never asked, as nothing here signs in.

import { spawn, type ChildProcess } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test as base, expect } from '@playwright/test';

const target = fileURLToPath(new URL('../../target', import.meta.url));

/** A port that was free a moment ago: `public_url` has to name it before the server starts. */
function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const probe = createServer();
    probe.once('error', reject);
    probe.listen(0, '127.0.0.1', () => {
      const address = probe.address();
      probe.close(() => (address && typeof address === 'object' ? resolve(address.port) : reject(new Error('no port'))));
    });
  });
}

async function start(name: string): Promise<{ url: string; child: ChildProcess; folder: string }> {
  mkdirSync(join(target, 'e2e'), { recursive: true });
  const folder = mkdtempSync(join(target, 'e2e', 'server-'));
  const data = join(folder, 'data');
  mkdirSync(data, { mode: 0o700 });
  chmodSync(data, 0o700);
  writeFileSync(join(folder, 'secret'), 'made-up-client-secret\n', { mode: 0o600 });
  const url = `http://127.0.0.1:${await freePort()}`;
  const config = join(folder, 'config.toml');
  const lines = [
    `data_dir = ${JSON.stringify(data)}`,
    `public_url = "${url}"`,
    'insecure_development = true',
    `name = ${JSON.stringify(name)}`,
    `listen = "${url.slice('http://'.length)}"`,
    '[identity_provider]',
    'issuer = "https://login.orbis.example"',
    'client_id = "khairan-server"',
    `client_secret_file = ${JSON.stringify(join(folder, 'secret'))}`,
  ];
  writeFileSync(config, `${lines.join('\n')}\n`, { mode: 0o600 });

  const env = { ...process.env };
  delete env.KHAIRAN_OIDC_CLIENT_SECRET;
  const child = spawn(join(target, 'debug', 'khairan-server'), ['serve', '--config', config], { env, stdio: ['ignore', 'ignore', 'pipe'] });
  await new Promise<void>((resolve, reject) => {
    let said = '';
    child.stderr!.on('data', (chunk: Buffer) => {
      said += chunk.toString();
      if (said.includes('listening on ')) resolve();
    });
    child.once('exit', (code) => reject(new Error(`the server stopped (${code}): ${said}`)));
    child.once('error', reject);
  });
  return { url, child, folder };
}

interface Fixtures {
  /** What the page or the browser refused or complained of: empty at the end of every test. */
  complaints: string[];
}

export const test = base.extend<Fixtures, { server: string }>({
  server: [
    async ({}, use) => {
      const { url, child, folder } = await start('Orbis');
      await use(url);
      child.removeAllListeners('exit');
      child.kill();
      rmSync(folder, { recursive: true, force: true });
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ server }, use) => use(server),
  complaints: [
    async ({ page }, use) => {
      const complaints: string[] = [];
      // A violation of the Content-Security-Policy is an event and a line of the console.
      page.on('console', (message) => {
        if (message.type() === 'error' || message.type() === 'warning') complaints.push(message.text());
      });
      page.on('pageerror', (error) => complaints.push(error.message));
      await page.exposeFunction('violated', (what: string) => complaints.push(what));
      await page.addInitScript(() => {
        document.addEventListener('securitypolicyviolation', (e) =>
          (window as unknown as { violated(what: string): void }).violated(`${e.violatedDirective} ${e.blockedURI}`),
        );
      });
      await use(complaints);
      expect(complaints).toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };
