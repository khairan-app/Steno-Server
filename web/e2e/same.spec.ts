// The same meeting recorded by several people (#47), in the page of each meeting under « Mon compte ».

import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

test.use({ seed: 'same' });

const shared = (page: Page) => page.locator('section[aria-labelledby="shared"]');
/** The lines of the meetings that took place at the same time: the log below has its own. */
const others = (page: Page) => shared(page).locator('ul').getByRole('listitem');
const events = (page: Page) => shared(page).locator('ol').getByRole('listitem');
const said = (page: Page) => page.locator('.toast');
const YES = /^C’est la même réunion : réunion [0-9a-f]{8}$/;
const NO = /^Ce n’est pas la même : réunion [0-9a-f]{8}$/;

/** Opens the page of the one meeting Léa shared. */
async function open(page: Page): Promise<void> {
  await signIn(page, 'lea', '/account');
  await shared(page).getByRole('button', { name: /^(Afficher mes réunions partagées|Show my shared meetings)$/ }).click();
  await shared(page).getByRole('button', { name: /^(Qui l’a reçue : réunion|Who received it: meeting) / }).click();
  await expect(others(page)).toHaveCount(3);
}

for (const [locale, words] of [
  ['fr-FR', { file: 'Le même fichier', linked: 'Liée : c’est la même réunion.', suggested: 'est-ce la même réunion ?', by: 'partagée par Hugo Bernard' }],
  ['en-US', { file: 'The same file', linked: 'Linked: it is the same meeting.', suggested: 'is it the same meeting?', by: 'shared by Hugo Bernard' }],
] as const) {
  test.describe(locale, () => {
    test.use({ locale });
    for (const colorScheme of ['light', 'dark'] as const) {
      for (const width of [1280, 390]) {
        test(`what may be the same meeting, ${colorScheme}, ${width}: accessible and within its width`, async ({ page }) => {
          await page.emulateMedia({ colorScheme });
          await page.setViewportSize({ width, height: 844 });
          await open(page);
          await expect(others(page).filter({ hasText: words.file })).toContainText(words.by);
          await expect(others(page).filter({ hasText: words.linked })).toContainText('Bruno Petit');
          await expect(others(page).filter({ hasText: words.suggested })).toContainText('Bruno Petit');
          expect((await new AxeBuilder({ page }).include('section[aria-labelledby="shared"]').analyze()).violations).toEqual([]);
          expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
        });
      }
    }
  });
}

test('with the keyboard: a suggestion is taken, then undone, and the focus stays on its line', async ({ page }) => {
  await open(page);
  // Nobody undoes what links two copies of one file.
  await expect(others(page).filter({ hasText: 'Le même fichier' }).getByRole('button')).toHaveCount(0);
  const suggested = others(page).filter({ hasText: 'est-ce la même réunion ?' });
  const name = await suggested.locator('strong').innerText();
  const line = others(page).filter({ hasText: name });
  await expect(line.getByRole('button')).toHaveText(['C’est la même réunion', 'Ce n’est pas la même']);

  await line.getByRole('button', { name: YES }).press('Enter');
  await expect(line).toContainText('Liée : c’est la même réunion.');
  await expect(line).toBeFocused();
  await expect(said(page)).toHaveText('C’est noté : c’est la même réunion.');
  // The log below says it at once, and names both.
  await expect(events(page).first()).toContainText('Léa Martin a dit que deux réunions sont la même.');
  await expect(events(page).first()).toContainText(name);
  await expect(events(page).first()).toContainText('partagée par Bruno Petit');

  await line.getByRole('button', { name: NO }).press('Enter');
  await expect(line).toContainText('quelqu’un a dit que ce n’est pas la même réunion.');
  await expect(line).toBeFocused();
  await expect(line.getByRole('button')).toHaveText(['C’est la même réunion']);
  await expect(events(page).first()).toContainText('Léa Martin a dit que deux réunions ne sont pas la même.');
  await expect(page.locator('main')).not.toContainText(/made-up|meeting_(un)?linked/);
});

test('with the mouse: one of the two undoes the link of the server, and the other sees it', async ({ page, browser, server }) => {
  await open(page);
  const linked = others(page).filter({ hasText: 'Liée : c’est la même réunion.' });
  const name = await linked.locator('strong').innerText();
  await linked.getByRole('button', { name: NO }).click();
  await expect(others(page).filter({ hasText: name })).toContainText('Pas liée');

  // Bruno shared two: the one she named, whose log he opens from his own.
  const context = await browser.newContext({ baseURL: server, locale: 'fr-FR', ignoreHTTPSErrors: true });
  const his = await context.newPage();
  await signIn(his, 'bruno', '/account');
  await shared(his).getByRole('button', { name: 'Afficher mes réunions partagées' }).click();
  await shared(his).getByRole('listitem').filter({ hasText: name }).getByRole('button', { name: /^Qui l’a reçue : / }).click();
  await expect(others(his).filter({ hasText: 'partagée par Léa Martin' })).toContainText('quelqu’un a dit que ce n’est pas la même réunion.');
  await context.close();
});

test('a meeting withdrawn meanwhile: the page says so, and the focus stays in the list', async ({ page, browser, server }) => {
  await open(page);
  const suggested = others(page).filter({ hasText: 'est-ce la même réunion ?' });
  const name = (await suggested.locator('strong').innerText()).replace('Réunion ', '');
  const context = await browser.newContext({ baseURL: server, locale: 'fr-FR', ignoreHTTPSErrors: true });
  const his = await context.newPage();
  await signIn(his, 'bruno', '/account');
  const me = await (await his.request.get('/web/api/me')).json();
  const headers = { 'X-CSRF-Token': me.csrf_token, Origin: new URL(his.url()).origin };
  const withdraw = async (id: string) =>
    expect((await his.request.delete(`/web/api/me/meetings/${id}`, { headers })).status()).toBe(204);
  const meetings: string[] = (await (await his.request.get('/web/api/me/meetings')).text()).match(/[0-9a-f]{8}-[0-9a-f-]{27}/g) ?? [];
  await withdraw(meetings.find((id) => id.startsWith(name)) ?? '');
  await context.close();

  await suggested.getByRole('button', { name: YES }).press('Enter');
  await expect(shared(page).getByRole('alert')).toContainText('n’existe pas');
  await expect(others(page)).toHaveCount(2);
  await expect(page.getByRole('heading', { name: 'La même réunion ?' })).toBeFocused();
});

test('a project archived meanwhile takes no link, and says so', async ({ page }) => {
  await open(page);
  const suggested = others(page).filter({ hasText: 'est-ce la même réunion ?' });
  await expect(suggested).toHaveCount(1);
  const me = await (await page.request.get('/web/api/me')).json();
  const project = (await (await page.request.get('/web/api/projects')).json()).projects[0].id;
  const headers = { 'X-CSRF-Token': me.csrf_token, Origin: new URL(page.url()).origin };
  expect((await page.request.post(`/web/api/projects/${project}/archive`, { headers, data: {} })).status()).toBe(204);

  await suggested.getByRole('button', { name: YES }).click();
  await expect(shared(page).getByRole('alert')).toContainText('Ce projet est archivé : il ne reçoit plus rien de nouveau.');
  await expect(shared(page)).toContainText('un lien peut encore être défait, mais pas ajouté.');
  await expect(suggested.getByRole('button')).toHaveText(['Ce n’est pas la même']);
  await suggested.getByRole('button', { name: NO }).click();
  await expect(shared(page).getByRole('alert')).toHaveCount(0);
  await expect(others(page).getByRole('button', { name: YES })).toHaveCount(0);
});

test('the log of the administration names the two meetings of a link', async ({ page }) => {
  await signIn(page, 'lea', '/admin/log');
  const link = page.getByRole('listitem').filter({ hasText: 'Le serveur a lié deux réunions qui ont eu lieu en même temps' }).first();
  await expect(link.getByRole('button', { name: /^Réunion [0-9a-f]{8}$/ })).toHaveCount(2);
});
