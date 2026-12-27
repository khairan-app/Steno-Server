// Why a person reads a project: asked for on a member's line, on « Personnes » and in « Mon
// compte », with the keyboard, on a phone and in both languages.

import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const phone = { width: 390, height: 844 };

async function checked(page: Page) {
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(phone.width);
}

test('an administrator reads the projects of one person, and that person reads their own', async ({ page }) => {
  await page.setViewportSize(phone);
  await signIn(page, 'lea', '/admin/people');
  const open = page.getByRole('button', { name: 'Projets lisibles par Chloé Nguyen' });
  await open.focus();
  await page.keyboard.press('Enter');
  const row = page.getByRole('listitem').filter({ has: open });
  await expect(row).toContainText('Refonte du site');
  await expect(row).toContainText('Donné à son nom : Lecteur, par Léa Martin le ');
  // No group was chosen: nothing is said of groups.
  await expect(row).not.toContainText('annuaire');
  await checked(page);

  await page.context().clearCookies();
  await signIn(page, 'chloe', '/account');
  const mine = page.getByRole('region', { name: 'Les projets que vous lisez, et pourquoi' });
  await expect(mine).toContainText('Refonte du site');
  await expect(mine).toContainText('Donné à votre nom : Lecteur, par Léa Martin le ');
  await expect(mine).not.toContainText('annuaire');
  await checked(page);
  // A plain member asks nothing about the others.
  await page.getByRole('link', { name: 'Refonte du site' }).first().click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Refonte du site');
  await expect(page.getByRole('button', { name: /^Pourquoi/ })).toHaveCount(0);
});

test.describe(() => {
  test.use({ seed: 'crowd' });

  test('an owner opens why on the line of a member by a group, with the keyboard', async ({ page }) => {
    await page.setViewportSize(phone);
    await signIn(page, 'lea');
    await page.getByRole('link', { name: 'Budget' }).click();
    const why = page.getByRole('button', { name: 'Pourquoi Hugo Bernard a accès' });
    await expect(why).toHaveAttribute('aria-expanded', 'false');
    // A role given by name alone is said whole on its line.
    await expect(page.getByRole('button', { name: 'Pourquoi Léa Martin a accès' })).toHaveCount(0);
    await why.focus();
    await page.keyboard.press('Enter');
    await expect(why).toHaveAttribute('aria-expanded', 'true');
    await expect(page.getByText(/^Par le groupe Équipe design\s: Propriétaire, donné par Léa Martin le /)).toBeVisible();
    await checked(page);
    await page.keyboard.press('Enter');
    await expect(page.getByText(/^Par le groupe Équipe design\s:/)).toHaveCount(0);

    await page.goto('/admin/people');
    const open = page.getByRole('button', { name: 'Projets lisibles par Hugo Bernard' });
    await open.click();
    const row = page.getByRole('listitem').filter({ has: open });
    await expect(row).toContainText('Par le groupe Équipe design');
    await expect(row).toContainText('dit les groupes de cette personne pour la dernière fois le ');
    await checked(page);
  });

  test('a role through a group names the group, in English too', async ({ browser, server }) => {
    const context = await browser.newContext({ locale: 'en-GB', baseURL: server, viewport: phone });
    const page = await context.newPage();
    await signIn(page, 'hugo', '/account');
    const mine = page.getByRole('region', { name: 'The projects you read, and why' });
    await expect(mine).toContainText('Through the group Équipe design: Owner, given by ');
    await expect(mine).toContainText('last said which groups you are in on ');
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    await context.close();
  });
});
