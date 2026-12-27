// « Règles » : what the server runs with, read by an administrator, with the keyboard, on a phone,
// in both languages and both themes.

import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const phone = { width: 390, height: 844 };

async function checked(page: Page) {
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme });
    // A button fades from one theme to the other: its colours are read once it has.
    await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished)));
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(phone.width);
}

test('an administrator reads the rules and the team settings, and copies them', async ({ page, context, browserName }) => {
  // Chromium asks for the right to write to the clipboard; the others have no such right to give.
  if (browserName === 'chromium') await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.setViewportSize(phone);
  await signIn(page, 'lea', '/admin/people');
  await page.getByRole('link', { name: 'Règles' }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Règles');
  const rules = page.getByRole('listitem');
  await expect(rules.filter({ hasText: 'access.sign_in_days' })).toContainText('7 jours au plus');
  await expect(rules.filter({ hasText: 'policy.max_file_bytes' })).toContainText('32 Mo');

  const settings = page.getByRole('region', { name: 'Texte des réglages d’équipe' });
  await expect(settings).toContainText('name = "Orbis"');
  await expect(settings).not.toContainText('operator');
  await expect(settings).not.toContainText('audio_retention_days');
  await expect(page.getByText(/Laissé de côté.*privacy\.audio_retention_days/)).toBeVisible();
  await page.getByRole('button', { name: 'Copier' }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByText('Les réglages d’équipe ont été copiés.')).toBeVisible();
  // Read back by pasting, which every engine lets a test do.
  await page.evaluate(() => document.body.append(Object.assign(document.createElement('textarea'), { id: 'pasted' })));
  await page.locator('#pasted').press('ControlOrMeta+V');
  await expect(page.locator('#pasted')).toHaveValue((await settings.textContent())!);
  await page.evaluate(() => document.getElementById('pasted')!.remove());
  await checked(page);

  // The link leads to the log, on the events of this kind.
  await page.getByRole('link', { name: 'Voir le journal de l’administration' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Journal');
  await expect(page.getByLabel('Type')).toHaveValue('administration');
});

test.describe(() => {
  test.use({ seed: 'crowd' });

  test('without team settings it says so, in English too', async ({ browser, server }) => {
    const context = await browser.newContext({ locale: 'en-GB', baseURL: server, viewport: phone });
    const page = await context.newPage();
    await signIn(page, 'lea', '/admin/rules');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Rules');
    await expect(page.getByText('No team settings are sent to the apps.')).toBeVisible();
    await expect(page.getByRole('region', { name: /team settings/ }).locator('pre')).toHaveCount(0);
    await checked(page);
    await context.close();
  });
});
