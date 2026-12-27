// The pictures a review looks at. Not a test: run with SCREENSHOTS=<folder>.
import type { Page } from '@playwright/test';
import { as, expect, signIn, test } from './server';

const folder = process.env.SCREENSHOTS;
test.skip(!folder, 'set SCREENSHOTS to the folder to write to');

// WebKit's screenshots add a style sheet of Playwright's own, which the pages' policy refuses: the
// pages' own violations are caught by the tests.
test.afterEach(({ complaints, browserName }) => {
  if (browserName !== 'webkit') return;
  const ours = complaints.filter((said) => !/stylesheet|^style-src-elem inline$/.test(said));
  complaints.splice(0, complaints.length, ...ours);
});

const region = (page: Page, name: string) => page.getByRole('region', { name });
const project = (page: Page, name: string) => page.getByRole('link', { name }).click();
const member = (page: Page, name: string, button: RegExp) =>
  region(page, 'Membres').getByRole('listitem').filter({ hasText: name }).getByRole('button', { name: button }).click();

const shots: Record<string, (page: Page) => Promise<unknown>> = {
  projects: async () => {},
  'project-owner': async (page) => {
    await project(page, 'Refonte du site');
    await page.getByRole('button', { name: 'Afficher l’historique' }).click();
    await page.getByRole('searchbox').fill('bruno');
    await page.getByRole('searchbox').press('Enter');
    await expect(page.getByText('Déjà membre').first()).toBeVisible();
  },
  'project-reader-archived': (page) => project(page, 'Déménagement des bureaux'),
  'project-administrator': async (page) => {
    await page.goto('/admin/projects');
    await project(page, 'Recrutement 2027');
  },
  account: (page) => page.goto('/account'),
  'admin-people': (page) => page.goto('/admin/people'),
  'admin-projects': (page) => page.goto('/admin/projects'),
  'admin-groups': async (page) => {
    await page.goto('/admin/groups');
    await page.getByLabel('Valeur envoyée par l’annuaire').fill('orbis-design');
    await page.getByLabel('Nom affiché').fill('Équipe design');
    await page.getByRole('button', { name: 'Ajouter le groupe' }).click();
    await expect(page.getByRole('listitem').filter({ hasText: 'orbis-design' })).toBeVisible();
  },
  'project-groups': async (page) => {
    await page.goto('/admin/groups');
    await page.getByLabel('Valeur envoyée par l’annuaire').fill('orbis-product');
    await page.getByLabel('Nom affiché').fill('Équipe produit');
    await page.getByRole('button', { name: 'Ajouter le groupe' }).click();
    await page.goto('/');
    await project(page, 'Refonte du site');
    await region(page, 'Groupes').getByLabel('Groupe à ajouter').selectOption({ label: 'Équipe produit' });
    await region(page, 'Groupes').getByRole('button', { name: 'Ajouter' }).click();
    await page.getByRole('dialog').getByRole('button', { name: 'Ajouter au projet' }).click();
    await expect(region(page, 'Groupes').getByRole('listitem')).toBeVisible();
  },
  'admin-rules': async (page) => {
    await page.goto('/admin/rules');
    await expect(page.getByRole('button', { name: 'Copier' })).toBeVisible();
  },
  'admin-log': async (page) => {
    await page.goto('/admin/log');
    await expect(page.getByRole('listitem').first()).toBeVisible();
    await page.getByRole('button', { name: 'Vérifier maintenant' }).click();
    await expect(page.getByText(/Journal intact/)).toBeVisible();
  },
  'admin-old-version': async (page) => {
    await page.route('**/web/api/admin/server', (route) =>
      route.fulfill({ json: { version: '0.1.0', built_at: '2026-03-03T12:00:00Z', older_than_set: true } }),
    );
    await page.goto('/admin/people');
    await expect(page.getByText(/Vérifiez s’il en existe/)).toBeVisible();
  },
  'admin-log-refused': async (page) => {
    await page.goto('/admin/log?download=busy');
    await expect(page.getByRole('alert')).toBeVisible();
    await expect(page.getByRole('listitem').first()).toBeVisible();
  },
  'admin-log-person': async (page) => {
    await page.goto('/admin/people');
    await page.getByRole('button', { name: 'Ses actions : Chloé Nguyen' }).click();
    await page.getByRole('button', { name: 'Voir ses actions' }).click();
    await expect(page.getByRole('listitem').first()).toBeVisible();
  },
  'dialog-log-person': async (page) => {
    await page.goto('/admin/people');
    await page.getByRole('button', { name: 'Ses actions : Chloé Nguyen' }).click();
    await expect(page.getByRole('dialog')).toBeVisible();
  },
  'project-readings': async (page) => {
    await project(page, 'Refonte du site');
    await page.getByRole('button', { name: 'Afficher les lectures' }).click();
    await expect(page.getByRole('region', { name: 'Lectures' }).getByRole('listitem')).toHaveCount(3);
  },
  'not-found': (page) => page.goto('/projects/nothing-here'),
  'dialog-new-project': (page) => page.getByRole('button', { name: 'Nouveau projet' }).click(),
  'dialog-role': async (page) => {
    await project(page, 'Refonte du site');
    await member(page, 'Bruno Petit', /Modifier le rôle/);
  },
  'dialog-remove': async (page) => {
    await project(page, 'Refonte du site');
    await member(page, 'Bruno Petit', /Retirer/);
  },
  'dialog-last-owner': async (page) => {
    await project(page, 'Refonte du site');
    await member(page, 'Léa Martin', /Quitter/);
    await page.getByRole('dialog').getByRole('button', { name: 'Quitter le projet' }).click();
    await expect(page.getByRole('dialog').getByRole('alert')).toBeVisible();
  },
  'dialog-close-account': async (page) => {
    await page.goto('/admin/people');
    await page.getByRole('button', { name: 'Fermer le compte de Bruno Petit' }).click();
  },
  'project-owner-archived': (page) => project(page, 'Déménagement des bureaux'),
  'dialog-archive': async (page) => {
    await project(page, 'Refonte du site');
    await page.getByRole('button', { name: 'Archiver le projet' }).click();
  },
  'dialog-delete': async (page) => {
    await project(page, 'Refonte du site');
    await page.getByRole('button', { name: 'Supprimer le projet' }).click();
  },
  'dialog-delete-without-owner': async (page) => {
    await page.goto('/admin/projects');
    await page.getByRole('button', { name: 'Supprimer Ancien partenariat' }).click();
  },
  'connection-ended': async (page) => {
    await project(page, 'Refonte du site');
    await page.getByRole('button', { name: 'Renommer' }).click();
    await page.context().clearCookies({ name: '__Host-khairan-session' });
    await page.getByRole('button', { name: 'Enregistrer' }).click();
    await expect(page.getByRole('alert').first()).toBeVisible();
  },
};

for (const colorScheme of ['light', 'dark'] as const) {
  for (const width of [1280, 390]) {
    const viewport = { width, height: width === 390 ? 844 : 800 };
    const picture = async (page: Page, name: string) => {
      const dialog = name.startsWith('dialog');
      await page.screenshot({ path: `${folder}/${name}-${colorScheme}-${width}.png`, fullPage: !dialog });
    };

    for (const [name, go] of Object.entries(shots)) {
      test(`${name} ${colorScheme} ${width}`, async ({ page }) => {
        await page.emulateMedia({ colorScheme });
        await page.setViewportSize(viewport);
        // Léa owns the archived project: Hugo only reads it.
        await signIn(page, name === 'project-reader-archived' ? 'hugo' : 'lea');
        await go(page);
        await expect(page.getByRole('heading', { level: 1 }).first()).toBeAttached();
        await expect(page.getByText('Chargement…')).toHaveCount(0);
        await picture(page, name);
        if (name === 'projects' && width === 390) {
          await page.getByRole('button', { name: 'Menu' }).click();
          await picture(page, 'menu');
        }
      });
    }

    test(`notice ${colorScheme} ${width}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme });
      await page.setViewportSize(viewport);
      await signIn(page, 'nadia');
      await expect(page.getByRole('button', { name: 'J’ai lu' })).toBeVisible();
      await expect(page.getByText('Chargement…')).toHaveCount(0);
      await picture(page, 'notice');
    });

    test(`sign-in ${colorScheme} ${width}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme });
      await page.setViewportSize(viewport);
      await as(page.context(), 'lea');
      await page.goto('/');
      await expect(page.getByRole('heading', { level: 1 })).toHaveText('Orbis');
      await picture(page, 'sign-in');
    });
  }
}
