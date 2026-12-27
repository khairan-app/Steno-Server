// The page that asks the person to let the app sign in (docs/design.md, section 5), which the
// server writes itself, with what stands for the app listening on this computer.

import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { as, expect, test } from './server';

/** The app's side: an address of this computer that keeps what the browser brings. */
async function listening(): Promise<{ redirect: string; brought: URLSearchParams[]; server: Server }> {
  const brought: URLSearchParams[] = [];
  const server = createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    if (url.pathname === '/callback') brought.push(url.searchParams);
    response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
    response.end('<!doctype html><title>App</title><h1>Back in the app</h1>');
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  return { redirect: `http://127.0.0.1:${(server.address() as AddressInfo).port}/callback`, brought, server };
}

/** Firefox asks for the site's icon while the page is already gone, and says the policy refused it. */
function withoutFirefoxNoise(complaints: string[]): void {
  complaints.splice(0, complaints.length, ...complaints.filter((line) => !/favicon\.ico/.test(line)));
}

/** Opens what the app opens, and arrives on the page that asks. */
async function asked(page: Page, redirect: string): Promise<void> {
  await as(page.context(), 'lea');
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: 'khairan-app',
    redirect_uri: redirect,
    state: 'made-up-state',
    code_challenge: 'a'.repeat(43),
    code_challenge_method: 'S256',
  });
  await page.goto(`/oauth/authorize?${query}`);
  await expect(page).toHaveURL(/\/oauth\/consent\?request=/);
}

/** Moves to a button with the keyboard. Safari's Tab passes buttons by unless Option is held. */
async function tabTo(page: Page, name: string, browser: string): Promise<void> {
  const button = page.getByRole('button', { name, exact: true });
  const key = browser === 'webkit' ? 'Alt+Tab' : 'Tab';
  for (let presses = 0; presses < 4; presses++) {
    await page.keyboard.press(key);
    if (await button.evaluate((element) => element === document.activeElement)) return;
  }
  await expect(button).toBeFocused();
}

for (const colorScheme of ['light', 'dark'] as const) {
  for (const width of [1280, 390]) {
    test(`the page that asks, ${colorScheme}, ${width} px: accessible and within its width`, async ({ page }) => {
      await page.emulateMedia({ colorScheme });
      await page.setViewportSize({ width, height: 844 });
      const app = await listening();
      await asked(page, app.redirect);
      await expect(page.getByRole('heading', { level: 1 })).toHaveText('Autoriser Khairan à se connecter ?');
      await expect(page.getByRole('main')).toContainText('se connecter à Orbis en tant que Léa Martin.');
      expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
      // Drawn for the scheme: dark text on light, or the reverse.
      const background = await page.evaluate(() => getComputedStyle(document.documentElement).colorScheme);
      expect(background).toBe('light dark');
      app.server.close();
    });
  }
}

test('allowed with the keyboard, the app gets its code', async ({ page, browserName, complaints }) => {
  const app = await listening();
  await asked(page, app.redirect);
  expect(app.brought).toEqual([]);
  await tabTo(page, 'Autoriser', browserName);
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'Back in the app' })).toBeVisible();
  expect(app.brought.map((query) => [query.get('state'), query.get('code')?.length])).toEqual([['made-up-state', 43]]);

  // The back button, once the time of a double click is past: a sentence, and nothing more for the app.
  await page.waitForTimeout(2100);
  await page.goBack();
  const again = page.getByRole('button', { name: 'Autoriser', exact: true });
  if (await again.isVisible()) await again.click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText("Cette demande n'est plus valable");
  expect(app.brought).toHaveLength(1);
  // The browser's own line for the answer that says so.
  complaints.splice(0, complaints.length, ...complaints.filter((line) => !/status of 400 /.test(line)));
  withoutFirefoxNoise(complaints);
  app.server.close();
});

test('a double click on « Autoriser » signs in all the same', async ({ page, complaints }) => {
  const app = await listening();
  await asked(page, app.redirect);
  await page.getByRole('button', { name: 'Autoriser', exact: true }).dblclick();
  await expect(page.getByRole('heading', { name: 'Back in the app' })).toBeVisible();
  // The browser may bring the answer twice: it is the same.
  expect(new Set(app.brought.map((query) => query.get('code'))).size).toBe(1);
  expect(app.brought[0].get('code')).toHaveLength(43);
  withoutFirefoxNoise(complaints);
  app.server.close();
});

test('refused with the keyboard, the app is told', async ({ page, browserName, complaints }) => {
  const app = await listening();
  await asked(page, app.redirect);
  await tabTo(page, 'Refuser', browserName);
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'Back in the app' })).toBeVisible();
  expect(app.brought.map((query) => [query.get('state'), query.get('error'), query.get('code')])).toEqual([
    ['made-up-state', 'access_denied', null],
  ]);
  withoutFirefoxNoise(complaints);
  app.server.close();
});

test.describe('in English', () => {
  test.use({ locale: 'en-GB' });

  test('the page is in English and the press reaches the app', async ({ page, complaints }) => {
    const app = await listening();
    await asked(page, app.redirect);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Allow Khairan to sign in?');
    await expect(page.getByRole('main')).toContainText('asks to sign in to Orbis as Léa Martin.');
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    await page.getByRole('button', { name: 'Allow', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Back in the app' })).toBeVisible();
    expect(app.brought[0].get('code')).toHaveLength(43);
    withoutFirefoxNoise(complaints);
    app.server.close();
  });
});
