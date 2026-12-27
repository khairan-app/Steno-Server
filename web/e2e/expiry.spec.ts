// A role given to a person may end by itself: chosen as a day, shown to the owners and to the
// person, and said before an owner's role removes it.

import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const inDays = (days: number) => {
  const at = new Date();
  at.setDate(at.getDate() + days);
  return at;
};
const field = (at: Date) => `${at.getFullYear()}-${String(at.getMonth() + 1).padStart(2, '0')}-${String(at.getDate()).padStart(2, '0')}`;
const written = (at: Date, locale: string) => new Intl.DateTimeFormat(locale, { dateStyle: 'long' }).format(at);

async function open(page: Page) {
  await page.getByRole('link', { name: 'Refonte du site' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Refonte du site');
}

async function checked(page: Page, width: number) {
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
}

test('an end is chosen as a day, read by who it concerns, and removed by an owner’s role', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, 'lea');
  await open(page);
  const rows = page.getByRole('region', { name: /^Membres/ }).getByRole('listitem');
  const chloe = rows.filter({ hasText: 'Chloé' });
  const dialog = page.getByRole('dialog');
  const edit = () => chloe.getByRole('button', { name: 'Modifier le rôle de Chloé Nguyen' }).click();

  await edit();
  await expect(dialog.getByRole('radio', { name: 'Sans date de fin' })).toBeChecked();
  await dialog.getByRole('radio', { name: 'Jusqu’au' }).check();
  const day = dialog.getByLabel('Dernier jour');
  await expect(day).toHaveAttribute('min', field(inDays(0)));
  await day.fill(field(inDays(5)));
  await checked(page, 390);
  await dialog.getByRole('button', { name: 'Enregistrer' }).click();
  await expect(dialog).toHaveCount(0);
  const until = `Jusqu’au ${written(inDays(5), 'fr-FR')}`;
  await expect(chloe).toContainText(until);
  await expect(chloe).toContainText('Se termine bientôt');
  // Those that end soon come first.
  await expect(rows.first()).toContainText('Chloé');
  await checked(page, 390);

  // The day comes back as it was chosen, and saving it again changes nothing.
  await edit();
  await expect(day).toHaveValue(field(inDays(5)));
  await dialog.getByRole('button', { name: 'Enregistrer' }).click();
  await expect(chloe).toContainText(until);
  await page.getByRole('button', { name: 'Afficher l’historique' }).click();
  await expect(page.getByRole('region', { name: 'Historique' })).toContainText(`a changé la fin du rôle de Chloé Nguyen. ${until}.`);

  await page.context().clearCookies();
  await signIn(page, 'chloe');
  await expect(page.getByRole('link', { name: /Refonte du site/ })).toContainText(until);
  await open(page);
  await expect(page.getByText(/Votre rôle/)).toContainText(until);

  await page.context().clearCookies();
  await signIn(page, 'lea');
  await open(page);
  await edit();
  await dialog.getByRole('radio', { name: /Propriétaire/ }).check();
  await expect(dialog).toContainText('La date de fin sera retirée');
  await expect(dialog.getByRole('radio', { name: 'Jusqu’au' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Enregistrer' }).click();
  await expect(chloe).not.toContainText('Jusqu’au');
});
