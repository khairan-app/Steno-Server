// The real service on a loopback port the system chose, with its made-up identity provider and a
// made-up world (`crates/khairan-server/tests/browser_server.rs`): the sign-in is a real one. The
// one difference from an installation: the provider's name is resolved to this computer.

import { spawn } from 'node:child_process';
import { test as base, expect, type BrowserContext, type Page } from '@playwright/test';
import { proxy as startProxy } from './proxy';

export type Seed = 'orbis' | 'large' | 'crowd' | 'limits' | 'same';
export type Person = 'lea' | 'bruno' | 'chloe' | 'hugo' | 'markup' | 'emma' | 'nadia';

async function start(seed: Seed): Promise<{ url: string; stop: () => void }> {
  const child = spawn(process.env.BROWSER_SERVER!, ['serve_for_browsers', '--ignored', '--exact', '--nocapture'], {
    env: { ...process.env, SEED: seed },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let out = '';
  let err = '';
  child.stderr.on('data', (chunk: Buffer) => (err = (err + chunk.toString()).slice(-4000)));
  const url = await new Promise<string>((resolve, reject) => {
    child.stdout.on('data', (chunk: Buffer) => {
      out += chunk.toString();
      const said = out.match(/SERVER (https:\S+)\n/);
      if (said) resolve(said[1]);
    });
    child.once('exit', (code) => reject(new Error(`the server stopped (${code}): ${out}${err}`)));
    child.once('error', reject);
  });
  child.removeAllListeners('exit');
  // It serves until its input closes.
  return { url, stop: () => child.stdin.end() };
}

/** Who the made-up provider will say is at this browser. */
export async function as(context: BrowserContext, person: Person): Promise<void> {
  await context.addCookies([{ name: 'person', value: person, domain: 'id.orbis.example', path: '/' }]);
}

/** Signs `person` in from the button of the sign-in page, and arrives at `path`. */
export async function signIn(page: Page, person: Person, path = '/'): Promise<void> {
  await as(page.context(), person);
  await page.goto(path);
  await page.getByRole('link', { name: /^(Se connecter|Sign in)$/ }).click();
  // Hidden behind the menu on a phone: there all the same.
  await expect(page.locator('nav').first()).toBeAttached();
}

interface Fixtures {
  seed: Seed;
  server: string;
  /** What the page or the browser refused or complained of: empty at the end of every test. */
  complaints: string[];
}

export const test = base.extend<Fixtures>({
  proxy: async ({ browserName }, use) => {
    if (browserName !== 'webkit') return use(undefined);
    const { address, stop } = await startProxy();
    await use({ server: address });
    stop();
  },
  seed: ['orbis', { option: true }],
  server: async ({ seed }, use) => {
    const { url, stop } = await start(seed);
    await use(url);
    stop();
  },
  baseURL: async ({ server }, use) => use(server),
  complaints: [
    async ({ context }, use) => {
      const complaints: string[] = [];
      // A violation of the Content-Security-Policy is an event and a line of the console.
      context.on('console', (message) => {
        if (message.type() !== 'error' && message.type() !== 'warning') return;
        // The browser's own line for an answer the pages expect: not signed in, gone, refused.
        if (/^Failed to load resource: .* status of (401|403|404|409|429) /.test(message.text())) return;
        // Firefox's, about the made-up provider, which answers without anybody clicking on its page: a
        // real one asks for a password there.
        if (/“orbis\.example” has been classified as a bounce tracker/.test(message.text())) return;
        complaints.push(message.text());
      });
      context.on('weberror', (error) => complaints.push(error.error().message));
      await context.exposeFunction('violated', (what: string) => complaints.push(what));
      // Only on the server's own pages: the provider's page is made up.
      await context.addInitScript(() => {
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
