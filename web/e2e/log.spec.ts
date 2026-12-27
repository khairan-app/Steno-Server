import AxeBuilder from '@axe-core/playwright';
import { readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const heading = (page: Page) => page.getByRole('heading', { level: 1 });
const region = (page: Page, name: string | RegExp) => page.getByRole('region', { name });
const journal = (page: Page) => region(page, /^(Événements|Tout ce qu’a fait .*)$/);
const lines = (page: Page) => journal(page).getByRole('listitem');

async function checked(page: Page, width: number): Promise<void> {
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
}

for (const colorScheme of ['light', 'dark'] as const) {
  for (const width of [1280, 390]) {
    test(`the log, ${colorScheme}, ${width}: every state accessible and within its width`, async ({ page }) => {
      await page.emulateMedia({ colorScheme });
      await page.setViewportSize({ width, height: 844 });
      await signIn(page, 'lea', '/admin/log');
      await expect(heading(page)).toHaveText('Journal');
      await expect(lines(page).first()).toBeVisible();
      await checked(page, width);

      await journal(page).getByRole('button', { name: /^Ses actions : Chloé/ }).first().click();
      await expect(page.getByRole('dialog')).toBeVisible();
      await checked(page, width);
      await page.getByRole('button', { name: 'Voir ses actions' }).click();
      await expect(region(page, /^Tout ce qu’a fait Chloé/).getByRole('listitem').first()).toBeVisible();
      await checked(page, width);
      await page.getByRole('button', { name: 'Revenir à tout le journal' }).click();

      await journal(page).getByRole('button', { name: /^Réunion / }).first().click();
      await expect(page.getByText(/Tout ce que le journal dit de la réunion/)).toBeVisible();
      await checked(page, width);
      await page.getByRole('button', { name: 'Vérifier maintenant' }).click();
      await expect(page.getByText(/Journal intact/)).toBeVisible();
      await checked(page, width);

      await page.goto('/');
      await page.getByRole('link', { name: 'Refonte du site' }).click();
      await page.getByRole('button', { name: 'Afficher les lectures' }).click();
      await expect(region(page, 'Lectures').getByRole('listitem')).toHaveCount(3);
      await checked(page, width);
    });
  }
}

test('an administrator filters the log, and the meeting of an event leads to all of it', async ({ page }) => {
  await signIn(page, 'lea', '/admin/log');
  await page.getByLabel('Type').selectOption({ label: 'Lectures de réunions' });
  await page.getByRole('button', { name: 'Afficher', exact: true }).click();
  await expect(lines(page)).toHaveCount(3);
  await expect(lines(page).first()).toContainText('L’application de Chloé');

  // Days of the browser's zone: nothing before today, all of today.
  await page.getByLabel('Au').first().fill('2001-01-01');
  await page.getByRole('button', { name: 'Afficher', exact: true }).click();
  await expect(journal(page).getByText('Rien à montrer pour ce choix.')).toBeVisible();
  await page.getByLabel('Au').first().fill('');
  await page.getByRole('button', { name: 'Afficher', exact: true }).click();

  await lines(page).last().getByRole('button', { name: /^Réunion / }).click();
  await expect(page.getByRole('heading', { name: 'Événements' })).toBeFocused();
  await expect(lines(page).filter({ hasText: 'a partagé une réunion' })).toHaveCount(1);
  await expect(lines(page).filter({ hasText: 'a reçu une réunion' })).toHaveCount(2);
  // Never a title, never the name of an action.
  await expect(page.locator('main')).not.toContainText(/made-up|file_fetched|meeting_shared/);
});

test('what one person did is shown only after saying why, and the request is in the log', async ({ page }) => {
  await signIn(page, 'lea', '/admin/people');
  await page.getByRole('button', { name: 'Ses actions : Chloé Nguyen' }).click();
  const dialog = page.getByRole('dialog', { name: 'Voir tout ce qu’a fait Chloé Nguyen ?' });
  await expect(dialog).toContainText('inscrite dans le journal');
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  await dialog.getByRole('button', { name: 'Annuler' }).click();
  await page.getByLabel('Type').selectOption({ label: 'Le journal lui-même' });
  await page.getByRole('button', { name: 'Afficher', exact: true }).click();
  await expect(journal(page).getByText('Rien à montrer pour ce choix.')).toBeVisible();

  await page.getByRole('link', { name: 'Personnes' }).click();
  await page.getByRole('button', { name: 'Ses actions : Chloé Nguyen' }).click();
  await page.getByRole('button', { name: 'Voir ses actions' }).click();
  await expect(region(page, 'Tout ce qu’a fait Chloé Nguyen').getByRole('listitem').first()).toBeVisible();
  await page.getByRole('button', { name: 'Revenir à tout le journal' }).click();
  await expect(lines(page).first()).toContainText('Léa Martin a demandé tout ce qu’a fait Chloé Nguyen.');
});

test('the log downloads as a file, whole', async ({ page }) => {
  await signIn(page, 'lea', '/admin/log');
  for (const day of ['', '2001-01-01']) {
    await region(page, 'Téléchargement').getByLabel('Au').fill(day);
    const saved = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Télécharger' }).click();
    const file = await saved;
    expect(file.suggestedFilename()).toBe('khairan-audit.jsonl');
    const written = readFileSync((await file.path())!, 'utf8').trimEnd().split('\n');
    expect(JSON.parse(written.at(-1)!).action).toBe('audit_exported');
    // A period before anything holds its own event only.
    expect(written.length > 1).toBe(day === '');
  }
  await expect(heading(page)).toHaveText('Journal');
});

test('an owner sees who read what, and nobody else does', async ({ page }) => {
  await signIn(page, 'lea');
  await page.getByRole('link', { name: 'Refonte du site' }).click();
  await page.getByRole('button', { name: 'Afficher les lectures' }).click();
  const readings = region(page, 'Lectures');
  await expect(readings.getByRole('listitem')).toHaveCount(3);
  await expect(readings.getByRole('button', { name: /Ses actions/ })).toHaveCount(0);
  await readings.getByRole('button', { name: /^Réunion / }).first().click();
  await expect(page.getByRole('heading', { name: 'Lectures' })).toBeFocused();
  await expect(readings.getByRole('listitem').filter({ hasText: 'a partagé une réunion' })).toHaveCount(1);
  await readings.getByRole('button', { name: 'Toutes les réunions' }).click();
  await expect(readings.getByRole('listitem')).toHaveCount(3);

  await page.context().clearCookies();
  await signIn(page, 'chloe');
  await page.getByRole('link', { name: 'Refonte du site' }).click();
  await expect(page.getByRole('heading', { name: 'Membres' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Afficher les lectures' })).toHaveCount(0);
});

test('a download that is refused leaves the person in the pages, and says why', async ({ page }) => {
  await signIn(page, 'lea', '/admin/log');
  // The server refuses it for real: the form reaches it with a token that is not this page's.
  await page.route('**/web/api/admin/log/export', (route) => route.continue({ postData: 'csrf=&from=&until=' }));
  await page.getByRole('button', { name: 'Télécharger' }).click();
  await expect(page.getByRole('alert')).toHaveText('Le fichier n’a pas été téléchargé. Réessayez.');
  await expect(page).toHaveURL(/\/admin\/log$/);
  await expect(heading(page)).toHaveText('Journal');

  await page.goto('/admin/log?download=busy');
  await expect(page.getByRole('alert')).toContainText('deux téléchargements du journal sont déjà en cours');
  await page.goto('/admin/log?download=<b>anything</b>');
  await expect(lines(page).first()).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);

  await page.context().clearCookies({ name: '__Host-khairan-session' });
  await page.goto('/admin/log?download=signed-out');
  await expect(page.getByRole('alert')).toHaveText('Le fichier n’a pas été téléchargé : votre connexion avait pris fin.');
});

test('the administration says which version runs, and when it is older than the company set', async ({ page }) => {
  await signIn(page, 'lea', '/admin/people');
  await expect(page.getByText(/^Version \d+\.\d+\.\d+, construite le /)).toBeVisible();
  await expect(page.getByText(/Vérifiez s’il en existe une plus récente/)).toHaveCount(0);

  // This build is of today's sources: the server's answer is made old, its age is tested in Rust.
  await page.route('**/web/api/admin/server', (route) =>
    route.fulfill({ json: { version: '0.1.0', built_at: '2026-03-03T12:00:00Z', old_after_days: 90, older_than_set: true } }),
  );
  await page.getByRole('link', { name: 'Journal' }).click();
  await expect(page.getByText('Cette version a été construite le 3 mars 2026. Vérifiez s’il en existe une plus récente.')).toBeVisible();
  await expect(page.getByRole('link', { name: 'les versions publiées' })).toHaveAttribute('href', 'https://github.com/khairan-app/khairan-server/releases');
  await expect(page.getByText(/Ce serveur n’a rien demandé à internet/)).toBeVisible();
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await checked(page, width);
  }
});
