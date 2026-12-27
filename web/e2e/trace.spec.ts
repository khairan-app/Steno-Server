// « Ma trace » (#117), under « Mon compte ».

import AxeBuilder from '@axe-core/playwright';
import { readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const region = (page: Page, name: string) => page.getByRole('region', { name });

async function checked(page: Page, width: number): Promise<void> {
  // The two sections of this file: the rest of the page is checked in pages.spec.ts.
  const sections = new AxeBuilder({ page }).include('section[aria-labelledby="mine"]').include('section[aria-labelledby="shared"]');
  expect((await sections.analyze()).violations).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
}

for (const [locale, words] of [
  ['fr-FR', { log: 'Ce que le journal dit de vous', show: 'Afficher mon journal', shared: 'Ce que vous avez partagé', meetings: 'Afficher mes réunions partagées', who: /^Qui l’a reçue : réunion /, all: 'Toutes vos réunions' }],
  ['en-US', { log: 'What the log says of you', show: 'Show my log', shared: 'What you shared', meetings: 'Show my shared meetings', who: /^Who received it: meeting /, all: 'All your meetings' }],
] as const) {
  test.describe(locale, () => {
    test.use({ locale });
    for (const colorScheme of ['light', 'dark'] as const) {
      for (const width of [1280, 390]) {
        test(`my log and what I shared, ${colorScheme}, ${width}: every state accessible and within its width`, async ({ page }) => {
          await page.emulateMedia({ colorScheme });
          await page.setViewportSize({ width, height: 844 });
          await signIn(page, 'lea', '/account');
          const log = region(page, words.log);
          const shared = region(page, words.shared);
          // Nothing is read until it is opened.
          await expect(log.getByRole('listitem')).toHaveCount(0);
          await expect(shared.getByRole('listitem')).toHaveCount(0);
          await log.getByRole('button', { name: words.show }).click();
          await expect(log.getByRole('listitem').first()).toBeVisible();
          await shared.getByRole('button', { name: words.meetings }).click();
          await expect(shared.getByRole('listitem')).toHaveCount(5);
          await checked(page, width);
          await shared.getByRole('button', { name: words.who }).first().click();
          await expect(shared.getByRole('listitem').first()).toBeVisible();
          await expect(shared.getByRole('button', { name: words.all })).toBeVisible();
          await checked(page, width);
        });
      }
    }
  });
}

test('with the keyboard: a meeting one shared says who received it, and the focus follows', async ({ page }) => {
  await signIn(page, 'lea', '/account');
  const shared = region(page, 'Ce que vous avez partagé');
  await shared.getByRole('button', { name: 'Afficher mes réunions partagées' }).press('Enter');
  await expect(shared.getByRole('heading', { name: 'Ce que vous avez partagé' })).toBeFocused();
  await expect(shared.getByRole('heading', { level: 3 })).toHaveCount(2);

  // The meeting Chloé and Bruno received.
  const received = shared.getByRole('listitem').filter({ hasText: 'L’application de' });
  for (const button of await shared.getByRole('button', { name: /^Qui l’a reçue : / }).all()) {
    const name = (await button.getAttribute('aria-label'))!;
    await button.press('Enter');
    await expect(shared.getByRole('heading', { name: 'Ce que vous avez partagé' })).toBeFocused();
    await expect(shared.getByRole('listitem').last()).toContainText('a partagé une réunion');
    const count = await received.count();
    if (count === 2) {
      await expect(received).toContainText(['Bruno Petit', 'Chloé Nguyen']);
      // The seed reads with a browser's actor.
      await expect(received.first()).toContainText('Par ces pages');
    }
    await shared.getByRole('button', { name: 'Toutes vos réunions' }).press('Enter');
    await expect(shared.getByRole('button', { name })).toBeVisible();
    if (count === 2) break;
  }
  // Never a title.
  await expect(page.locator('main')).not.toContainText(/made-up|file_fetched|meeting_shared/);
});

test('one who received a meeting is told of it, and it does not open', async ({ page }) => {
  await signIn(page, 'chloe', '/account');
  const log = region(page, 'Ce que le journal dit de vous');
  await log.getByRole('button', { name: 'Afficher mon journal' }).press('Enter');
  const received = log.getByRole('listitem').filter({ hasText: 'L’application de Chloé Nguyen' });
  await expect(received).toHaveCount(2);
  await expect(received.first()).toContainText('Projet : Refonte du site');
  await expect(received.first()).toContainText('partagée par Léa Martin');
  await expect(log.getByRole('button', { name: /^Réunion / })).toHaveCount(0);

  const shared = region(page, 'Ce que vous avez partagé');
  await shared.getByRole('button', { name: 'Afficher mes réunions partagées' }).click();
  await expect(shared).toContainText('Aucune réunion que vous avez partagée n’est sur le serveur.');
});

test('a meeting of my log opens what I shared', async ({ page }) => {
  await signIn(page, 'bruno', '/account');
  const log = region(page, 'Ce que le journal dit de vous');
  await log.getByRole('button', { name: 'Afficher mon journal' }).click();
  await log.getByRole('button', { name: /^Réunion / }).first().click();
  const shared = region(page, 'Ce que vous avez partagé');
  await expect(shared.getByRole('heading', { name: 'Ce que vous avez partagé' })).toBeFocused();
  await expect(shared.getByRole('listitem').filter({ hasText: 'a partagé une réunion' })).toHaveCount(1);
});

test('my log downloads as a file, and a refused download says why', async ({ page }) => {
  await signIn(page, 'chloe', '/account');
  const button = page.getByRole('button', { name: 'Télécharger mon journal (JSON)' });
  const saved = page.waitForEvent('download');
  await button.click();
  const file = await saved;
  expect(file.suggestedFilename()).toBe('khairan-my-log.jsonl');
  const lines = readFileSync((await file.path())!, 'utf8').trimEnd().split('\n').map((line) => JSON.parse(line));
  expect(lines.filter((line) => line.action === 'file_fetched')).toHaveLength(2);

  await page.goto('/account?download=busy');
  await expect(page.getByRole('alert')).toContainText('un de vos téléchargements est déjà en cours');
  await expect(page).toHaveURL(/\/account$/);
});

const lines = (page: Page) => region(page, 'Ce que vous avez partagé').getByRole('listitem');
const withdrawButtons = (page: Page) => region(page, 'Ce que vous avez partagé').getByRole('button', { name: /^Retirer la réunion / });
const sharedList = (page: Page) => region(page, 'Ce que vous avez partagé').getByRole('button', { name: 'Afficher mes réunions partagées' });
const sharedHeading = (page: Page) => region(page, 'Ce que vous avez partagé').getByRole('heading', { name: 'Ce que vous avez partagé' });
const said = (page: Page) => page.locator('.toast');

/** A change made in another window of the same person. */
async function elsewhere(page: Page, path: (me: { id: string }) => string): Promise<void> {
  const me = await (await page.request.get('/web/api/me')).json();
  const headers = { 'X-CSRF-Token': me.csrf_token, Origin: new URL(page.url()).origin };
  expect((await page.request.delete(path(me), { headers })).status()).toBe(204);
}

const idOf = async (page: Page, project: string): Promise<string> =>
  (await (await page.request.get('/web/api/projects')).json()).projects.find((p: { name: string }) => p.name === project).id;

test('with the mouse: a meeting one shared is withdrawn after one question, and the next line has the focus', async ({ page }) => {
  await signIn(page, 'lea', '/account');
  await sharedList(page).click();
  await expect(lines(page)).toHaveCount(5);
  const first = lines(page).first();
  const id = (await first.locator('strong').innerText()).replace('Réunion ', '');
  const following = await lines(page).nth(1).locator('strong').innerText();
  const button = first.getByRole('button', { name: `Retirer la réunion ${id}` });
  await button.click();

  const dialog = page.getByRole('dialog', { name: `Retirer la réunion ${id} ?` });
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  await expect(dialog).toContainText(/Réunion [0-9a-f]{8}\s·\sProjet\s:\s(Refonte du site|Déménagement des bureaux)\s·\s+Envoyée le /);
  await expect(dialog).toContainText('Elle disparaît du serveur.');
  await expect(dialog).toContainText('Ce qui a été exporté reste. Votre réunion reste sur votre ordinateur.');
  await expect(dialog).not.toContainText('made-up');
  await dialog.getByRole('button', { name: 'Annuler' }).click();
  await expect(button).toBeFocused();
  await expect(lines(page)).toHaveCount(5);

  await button.click();
  await dialog.getByRole('button', { name: 'Retirer la réunion' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(lines(page)).toHaveCount(4);
  await expect(lines(page).first()).toContainText(following);
  await expect(lines(page).first()).toBeFocused();
  await expect(said(page)).toHaveText('La réunion a été retirée.');

  // The last one has no next: the section's heading.
  await withdrawButtons(page).last().click();
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer la réunion' }).click();
  await expect(lines(page)).toHaveCount(3);
  await expect(sharedHeading(page)).toBeFocused();
});

test('with the keyboard: withdrawn from the page of the meeting, which leads back to the list', async ({ page }) => {
  await signIn(page, 'lea', '/account');
  await sharedList(page).press('Enter');
  await expect(lines(page)).toHaveCount(5);
  const second = lines(page).nth(1);
  const name = await second.locator('strong').innerText();
  await second.getByRole('button', { name: /^Qui l’a reçue : / }).press('Enter');
  const shared = region(page, 'Ce que vous avez partagé');
  await expect(sharedHeading(page)).toBeFocused();
  await withdrawButtons(page).press('Enter');
  const dialog = page.getByRole('dialog');
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(withdrawButtons(page)).toBeFocused();
  await page.keyboard.press('Enter');
  await dialog.getByRole('button', { name: 'Retirer la réunion' }).press('Enter');

  await expect(lines(page)).toHaveCount(4);
  await expect(lines(page).nth(1)).toBeFocused();
  await expect(shared).not.toContainText(name);
  await expect(said(page)).toHaveText('La réunion a été retirée.');

  // My log still leads to it, where nothing is left to withdraw.
  const log = region(page, 'Ce que le journal dit de vous');
  await log.getByRole('button', { name: 'Afficher mon journal' }).press('Enter');
  await log.getByRole('button', { name }).first().press('Enter');
  await expect(shared.getByRole('listitem').filter({ hasText: 'a retiré une réunion de son partage' })).toHaveCount(1);
  await expect(withdrawButtons(page)).toHaveCount(0);
});

test('a meeting of a project one left has no button and says who can remove it', async ({ page }) => {
  await signIn(page, 'bruno', '/account');
  const project = await idOf(page, 'Comité produit');
  await sharedList(page).click();
  await expect(withdrawButtons(page)).toHaveCount(1);
  // Left in another window while the list is on the screen.
  await elsewhere(page, (me) => `/web/api/projects/${project}/members/${me.id}`);
  await withdrawButtons(page).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer la réunion' }).click();

  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(said(page)).toHaveText('Vous n’êtes plus membre de ce projet. La réunion y reste.');
  const why = 'Vous n’êtes plus membre de ce projet : un de ses propriétaires peut retirer la réunion.';
  await expect(lines(page)).toContainText([why]);
  await expect(withdrawButtons(page)).toHaveCount(0);
  await expect(region(page, 'Ce que vous avez partagé')).not.toContainText('Comité produit');
  await expect(lines(page).first()).toBeFocused();

  // And so it reads from the start, in its page too.
  await page.reload();
  await sharedList(page).click();
  await expect(lines(page)).toContainText([why]);
  await expect(withdrawButtons(page)).toHaveCount(0);
  await lines(page).getByRole('button', { name: /^Qui l’a reçue : / }).click();
  await expect(region(page, 'Ce que vous avez partagé')).toContainText(why);
  await expect(withdrawButtons(page)).toHaveCount(0);
});

test('a meeting gone meanwhile is said to be, and its line goes', async ({ page }) => {
  await signIn(page, 'lea', '/account');
  await sharedList(page).click();
  await expect(lines(page)).toHaveCount(5);
  const listed = await (await page.request.get('/web/api/me/meetings')).json();
  await elsewhere(page, () => `/web/api/me/meetings/${listed.meetings[0].id}`);
  await withdrawButtons(page).first().click();
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer la réunion' }).click();

  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(said(page)).toHaveText('Cette réunion n’est plus sur le serveur.');
  await expect(lines(page)).toHaveCount(4);
  await expect(lines(page).first()).toBeFocused();
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('a meeting whose reading failed is read again, and may then be withdrawn', async ({ page }) => {
  await signIn(page, 'lea', '/account');
  await sharedList(page).click();
  let fails = true;
  const refusal = { status: 429, headers: { 'Retry-After': '1' }, json: { error: { code: 'rate_limited', message: '' } } };
  await page.route(/\/web\/api\/me\/meetings\/[0-9a-f-]+$/, (route) => (fails ? route.fulfill(refusal) : route.continue()));
  await lines(page).first().getByRole('button', { name: /^Qui l’a reçue : / }).click();
  const shared = region(page, 'Ce que vous avez partagé');
  await expect(shared.getByRole('alert')).toHaveCount(1);
  await expect(withdrawButtons(page)).toHaveCount(0);
  fails = false;
  await shared.getByRole('button', { name: 'Réessayer' }).click();
  await expect(withdrawButtons(page)).toHaveCount(1);
  await expect(shared.getByRole('alert')).toHaveCount(0);
  await expect(sharedHeading(page)).toBeFocused();
});

test('the last line read is withdrawn and there are more: they are read', async ({ page }) => {
  // A first page of one line, as a list of more than fifty would have its fifty.
  await page.route('**/web/api/me/meetings', async (route) => {
    const answer = await route.fetch();
    const [first] = (await answer.json()).meetings;
    const next = `${first.project.id}.${Date.parse(first.sent_at)}.${first.id}`;
    await route.fulfill({ response: answer, json: { meetings: [first], next } });
  });
  await signIn(page, 'lea', '/account');
  await sharedList(page).click();
  await expect(lines(page)).toHaveCount(1);
  await withdrawButtons(page).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer la réunion' }).click();
  await expect(lines(page)).toHaveCount(4);
  await expect(lines(page).first()).toBeFocused();
});

test.describe('the question before a withdrawal, in English', () => {
  test.use({ locale: 'en-US' });
  for (const colorScheme of ['light', 'dark'] as const) {
    for (const width of [1280, 390]) {
      test(`${colorScheme}, ${width}: accessible and within its width`, async ({ page }) => {
        await page.emulateMedia({ colorScheme });
        await page.setViewportSize({ width, height: 844 });
        await signIn(page, 'lea', '/account');
        const shared = region(page, 'What you shared');
        await shared.getByRole('button', { name: 'Show my shared meetings' }).click();
        await shared.getByRole('button', { name: /^Remove meeting / }).first().click();
        const dialog = page.getByRole('dialog', { name: /^Remove meeting [0-9a-f]{8}\?$/ });
        await expect(dialog).toContainText('It goes from the server. At their next sync, it also goes from the computers that received it.');
        await expect(dialog).toContainText('What was exported stays. Your meeting stays on your computer.');
        await expect(dialog).toContainText('To share it again, use the Khairan app.');
        expect((await new AxeBuilder({ page }).include('dialog').analyze()).violations).toEqual([]);
        expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
        await dialog.getByRole('button', { name: 'Remove the meeting' }).click();
        await expect(said(page)).toHaveText('The meeting was removed.');
        await expect(shared.getByRole('listitem')).toHaveCount(4);
      });
    }
  }
});
