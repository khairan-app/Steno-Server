// « Personnes »: what is signed in, the day of the last sign-in, the groups, and finding who no
// longer comes. No hour anywhere on the page.
import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const line = (page: Page, name: string) => page.getByRole('main').getByRole('listitem').filter({ hasText: name });
const names = (page: Page) => page.locator('main ul.rows > li bdi.name');
const today = (language: string) => new Intl.DateTimeFormat(language, { dateStyle: 'long', timeZone: 'UTC' }).format(new Date());

async function checked(page: Page, width: number): Promise<void> {
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
}

test('each line says what is signed in, and signing out says how many first', async ({ page }) => {
  await signIn(page, 'lea', '/admin/people');
  await expect(line(page, 'Léa Martin')).toContainText(`Dernière connexion le ${today('fr-FR')}`);
  await expect(line(page, 'Léa Martin')).toContainText('Connecté : 1 ordinateur, 3 navigateurs');
  await expect(page.getByRole('main')).not.toContainText(/\d{1,2}:\d{2}/);

  const bruno = line(page, 'Bruno Petit');
  await expect(bruno).toContainText('Connecté : 1 navigateur');
  await bruno.getByRole('button', { name: 'Déconnecter les appareils de Bruno Petit' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText('Seront déconnectés : 1 navigateur.');
  await checked(page, 1280);
  await dialog.getByRole('button', { name: 'Déconnecter', exact: true }).click();
  // Read again: nothing left to sign out, so no button, and the focus is on the line.
  await expect(bruno).toContainText('Rien de connecté');
  await expect(bruno.getByRole('button', { name: /Déconnecter les appareils/ })).toHaveCount(0);
  await expect(bruno).toBeFocused();

  const chloe = line(page, 'Chloé Nguyen');
  await chloe.getByRole('button', { name: 'Fermer le compte de Chloé Nguyen' }).click();
  await dialog.getByRole('button', { name: 'Fermer le compte' }).click();
  await expect(chloe).toContainText('Compte fermé');
  await expect(chloe).toContainText('Dernière connexion le');
  await expect(chloe).not.toContainText(/Connecté|Rien de connecté/);
  await expect(chloe).toBeFocused();
});

test('the order is chosen with the keyboard', async ({ page, browserName }) => {
  await signIn(page, 'lea', '/admin/people');
  await line(page, 'Bruno Petit').getByRole('button', { name: /Déconnecter les appareils/ }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Déconnecter', exact: true }).click();
  await expect(line(page, 'Bruno Petit')).toContainText('Rien de connecté');
  // The line gets the focus a frame later: a key pressed before would go there.
  await expect(line(page, 'Bruno Petit')).toBeFocused();
  const byName = await names(page).allTextContents();

  await page.getByRole('searchbox', { name: 'Filtrer les personnes' }).focus();
  // WebKit, as Safari, keeps Tab for the fields: a list is one.
  await page.keyboard.press(browserName === 'webkit' ? 'Alt+Tab' : 'Tab');
  const sort = page.getByRole('combobox', { name: 'Tri' });
  await expect(sort).toBeFocused();
  // By its first letters, which every engine takes without opening the list.
  await page.keyboard.type('Connect');
  await expect(sort).toHaveValue('connected');
  const connected = await names(page).allTextContents();
  expect(connected).not.toEqual(byName);
  expect(connected.indexOf('Bruno Petit')).toBeGreaterThan(connected.indexOf('Léa Martin'));
  // Those with nothing signed in come last: Bruno, and Emma whose account is closed.
  expect(connected.slice(-2).sort()).toEqual(['Bruno Petit', 'Emma Leroy']);
});

test.describe('with groups', () => {
  test.use({ seed: 'crowd' });

  test('a line names the chosen groups, and the list is still cut at a hundred', async ({ page }) => {
    await signIn(page, 'lea', '/admin/people');
    await expect(names(page)).toHaveCount(100);
    await page.getByRole('searchbox', { name: 'Filtrer les personnes' }).fill('Hugo');
    await expect(line(page, 'Hugo Bernard')).toContainText('Groupes : Équipe design');
    await page.getByRole('searchbox', { name: 'Filtrer les personnes' }).fill('Personne 0007');
    await expect(line(page, 'Personne 0007')).toContainText('Groupes : Tout Orbis');
  });
});

for (const colorScheme of ['light', 'dark'] as const) {
  test(`the page reads in English on a phone, ${colorScheme}`, async ({ browser, server }) => {
    const context = await browser.newContext({ locale: 'en-GB', baseURL: server, viewport: { width: 390, height: 844 }, colorScheme });
    const page = await context.newPage();
    await signIn(page, 'lea', '/admin/people');
    const lea = line(page, 'Léa Martin');
    await expect(lea).toContainText(`Last sign-in on ${today('en-GB')}`);
    await expect(lea).toContainText('Signed in: 1 computer, 3 browsers');
    await page.getByRole('combobox', { name: 'Sort' }).selectOption({ label: 'Oldest sign-in first' });
    await expect(names(page).last()).toHaveText('Emma Leroy');
    await checked(page, 390);
    await line(page, 'Bruno Petit').getByRole('button', { name: 'Sign out devices of Bruno Petit' }).click();
    await expect(page.getByRole('dialog')).toContainText('This signs out: 1 browser.');
    await checked(page, 390);
    await context.close();
  });
}
