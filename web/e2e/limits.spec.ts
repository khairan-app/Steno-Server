// The storage limits, as the pages say them: the rules to an administrator, what a project holds to
// who may share there, what one holds to oneself, and nothing of a limit that is not set.

import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const phone = { width: 390, height: 844 };

async function checked(page: Page) {
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme });
    // A button fades from one theme to the other: its colours are read once none does. An
    // animation may be cancelled for another on the way, so its `finished` is not what is awaited.
    await expect.poll(() => page.evaluate(() => document.getAnimations().filter((animation) => animation.playState === 'running').length)).toBe(0);
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(phone.width);
}

async function open(page: Page, project: string) {
  await page.getByRole('link', { name: new RegExp(project) }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(project);
}

test.describe('with the three limits set', () => {
  test.use({ seed: 'limits' });

  for (const said of [
    {
      locale: 'fr-FR',
      rules: ['Les réunions partagées d’un projet occupent 2 Go au plus.', 'tous projets confondus, occupent 1 Go au plus.', 'occupent 100 Go au plus.'],
      list: /5\sMo\ssur\s2\sGo/,
      project: /Ses\sréunions\spartagées\soccupent\s5\sMo\ssur\s2\sGo\./,
      mine: /partagées\soccupent\s5\sMo\ssur\s1\sGo,\stous\sprojets\sconfondus\./,
    },
    {
      locale: 'en-GB',
      rules: ['A project’s shared meetings take 2 GB at most.', 'all projects together, take 1 GB at most.', 'take 100 GB at most.'],
      list: /5\sMB\sof\s2\sGB/,
      project: /Its\sshared\smeetings\stake\s5\sMB\sof\s2\sGB\./,
      mine: /you\sshared\stake\s5\sMB\sof\s1\sGB,\sall\sprojects\stogether\./,
    },
  ]) {
    test(`each is said what concerns them (${said.locale})`, async ({ browser, server }) => {
      const context = await browser.newContext({ locale: said.locale, baseURL: server, viewport: phone });
      const page = await context.newPage();
      await signIn(page, 'lea', '/admin/rules');
      const rules = page.getByRole('listitem');
      for (const [n, key] of ['policy.max_project_mb', 'policy.max_person_mb', 'policy.max_server_mb'].entries()) {
        await expect(rules.filter({ hasText: key })).toContainText(said.rules[n]);
      }
      await checked(page);

      await page.goto('/admin/projects');
      await expect(rules.filter({ hasText: 'Refonte du site' })).toContainText(said.list);
      await checked(page);

      await page.goto('/');
      await open(page, 'Refonte du site');
      await expect(page.getByText(said.project)).toBeVisible();
      await checked(page);

      await page.goto('/account');
      await expect(page.getByText(said.mine)).toBeVisible();
      await checked(page);
      await context.close();
    });
  }

  test('withdrawing on « Mon compte » is counted there at once', async ({ page }) => {
    await signIn(page, 'lea', '/account');
    const space = page.getByRole('region', { name: 'Place occupée' });
    await expect(space).toContainText(/5\sMo\ssur\s1\sGo/);
    const shared = page.getByRole('region', { name: 'Ce que vous avez partagé' });
    await shared.getByRole('button', { name: 'Afficher mes réunions partagées' }).click();
    const buttons = shared.getByRole('button', { name: /^Retirer la réunion / });
    await expect(buttons.first()).toBeVisible();
    for (let left = await buttons.count(); left > 0; left -= 1) {
      await buttons.first().click();
      await page.getByRole('dialog').getByRole('button', { name: 'Retirer la réunion' }).click();
      await expect(buttons).toHaveCount(left - 1);
    }
    await expect(space).toContainText(/occupent\s0\soctet\ssur\s1\sGo/);
  });

  test('a reader is told nothing of what a project holds', async ({ page }) => {
    await signIn(page, 'chloe');
    await open(page, 'Refonte du site');
    await expect(page.getByRole('listitem').first()).toBeVisible();
    await expect(page.getByText(/partagées occupent/)).toHaveCount(0);
  });
});

test('nothing is shown of a limit that is not set', async ({ page }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  await expect(page.getByRole('listitem').first()).toBeVisible();
  await expect(page.getByText(/partagées occupent/)).toHaveCount(0);
  await page.goto('/account');
  await expect(page.getByRole('heading', { level: 2, name: 'Appareils connectés' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Place occupée' })).toHaveCount(0);
  await page.goto('/admin/projects');
  await expect(page.getByRole('listitem').first()).toBeVisible();
  await expect(page.getByText(/ sur \d/)).toHaveCount(0);
  await page.goto('/admin/rules');
  await expect(page.getByRole('listitem').filter({ hasText: 'policy.max_person_mb' })).toContainText('Aucune limite');
});
