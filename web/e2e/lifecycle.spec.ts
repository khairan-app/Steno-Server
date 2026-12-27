import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, signIn, test } from './server';

const heading = (page: Page) => page.getByRole('heading', { level: 1 });
const open = async (page: Page, project: string) => {
  await page.getByRole('link', { name: project }).click();
  await expect(heading(page)).toHaveText(project);
};
const history = async (page: Page) => {
  await page.getByRole('button', { name: 'Afficher l’historique' }).click();
  return page.getByRole('region', { name: 'Historique' });
};
/** A change made beside the page, as another tab of the same person would. */
const elsewhere = (page: Page, method: string, path: string, body: unknown) =>
  page.evaluate(
    async ([method, path, body]) => {
      const me = (await (await fetch('/web/api/me')).json()) as { csrf_token: string };
      const headers = { 'X-CSRF-Token': me.csrf_token, 'Content-Type': 'application/json' };
      return (await fetch(path as string, { method: method as string, headers, body: JSON.stringify(body) })).status;
    },
    [method, path, body],
  );
const accessible = async (page: Page) => expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
const projectId = (page: Page) => new URL(page.url()).pathname.split('/').pop()!;

test('an owner archives a project and reopens it', async ({ page }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  await page.getByRole('button', { name: 'Archiver le projet' }).click();
  const dialog = page.getByRole('dialog', { name: 'Archiver « Refonte du site » ?' });
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  await expect(dialog).toContainText('rien de nouveau n’y entre');
  await accessible(page);
  await dialog.getByRole('button', { name: 'Archiver', exact: true }).click();
  await expect(page.getByText('Ce projet est archivé')).toBeVisible();
  await expect(heading(page)).toBeFocused();
  const log = await history(page);
  await expect(log).toContainText('Léa Martin a archivé le projet.');

  await page.getByRole('button', { name: 'Rouvrir le projet' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Rouvrir', exact: true }).click();
  await expect(page.getByText('Ce projet est archivé')).toHaveCount(0);
  await expect(log).toContainText('Léa Martin a rouvert le projet.');
});

test('an owner deletes a project by typing its name', async ({ page }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  const address = page.url();
  const offer = page.getByRole('button', { name: 'Supprimer le projet' });
  await offer.click();
  const dialog = page.getByRole('dialog', { name: 'Supprimer « Refonte du site » ?' });
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  for (const said of ['réunions partagées', 'gardent les leurs', 'prochaine synchronisation', 'sauvegarde']) await expect(dialog).toContainText(said);
  const confirm = dialog.getByRole('button', { name: 'Supprimer définitivement' });
  await expect(confirm).toBeDisabled();
  const name = dialog.getByLabel('Pour confirmer, saisissez le nom du projet');
  await name.fill('Refonte du');
  await expect(confirm).toBeDisabled();
  // Enter does not get round the button.
  await name.press('Enter');
  await expect(dialog).toBeVisible();
  await accessible(page);
  await page.keyboard.press('Escape');
  await expect(offer).toBeFocused();

  await offer.click();
  await expect(name).toHaveValue('');
  await name.fill(' Refonte du site ');
  await confirm.click();
  await expect(heading(page)).toHaveText('Mes projets');
  await expect(heading(page)).toBeFocused();
  await expect(page.getByRole('link', { name: 'Refonte du site' })).toHaveCount(0);
  await page.goto(address);
  await expect(page.getByRole('alert')).toContainText('n’existe pas');
});

test('only an owner is offered to archive or delete', async ({ page }) => {
  await signIn(page, 'bruno');
  await open(page, 'Refonte du site');
  await expect(page.getByRole('button', { name: /Archiver|Rouvrir|Supprimer/ })).toHaveCount(0);
});

test('an administrator manages a project of others from the administration, without archiving or deleting it', async ({ page }) => {
  await signIn(page, 'lea', '/admin/projects');
  await page.getByRole('link', { name: /Recrutement 2027/ }).click();
  await expect(page.getByRole('button', { name: 'Rejoindre le projet' })).toBeVisible();
  await expect(page.getByRole('button', { name: /Archiver|Rouvrir|Supprimer/ })).toHaveCount(0);
  const current = page.getByRole('navigation', { name: 'Navigation principale' }).locator('[aria-current="page"]');
  await expect(current).toHaveText('Administration');
  // Once a member, it is one of their projects.
  await page.getByRole('button', { name: 'Rejoindre le projet' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Rejoindre', exact: true }).click();
  await expect(current).toHaveText('Projets');
});

test('an administrator deletes a project that has no owner left, and no other', async ({ page }) => {
  await signIn(page, 'lea', '/admin/projects');
  await expect(page.getByRole('button', { name: /^Supprimer/ })).toHaveCount(1);
  await page.getByRole('button', { name: 'Supprimer Ancien partenariat' }).click();
  const dialog = page.getByRole('dialog', { name: 'Supprimer « Ancien partenariat » ?' });
  await expect(dialog).toContainText('1 réunion');
  await dialog.getByLabel('Pour confirmer, saisissez le nom du projet').fill('Ancien partenariat');
  await accessible(page);
  await dialog.getByRole('button', { name: 'Supprimer définitivement' }).click();
  await expect(page.getByRole('link', { name: /Ancien partenariat/ })).toHaveCount(0);
  await expect(heading(page)).toBeFocused();
});

test('a project that was given an owner meanwhile is not deleted, and the page says why', async ({ page }) => {
  await signIn(page, 'lea', '/admin/projects');
  await page.getByRole('link', { name: /Ancien partenariat/ }).click();
  await expect(heading(page)).toHaveText('Ancien partenariat');
  const id = projectId(page);
  const me = await page.evaluate(async () => ((await (await fetch('/web/api/me')).json()) as { id: string }).id);
  await page.goto('/admin/projects');
  await page.getByRole('button', { name: 'Supprimer Ancien partenariat' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('Pour confirmer, saisissez le nom du projet').fill('Ancien partenariat');
  expect(await elsewhere(page, 'PUT', `/web/api/projects/${id}/members/${me}`, { role: 'owner' })).toBe(204);
  await dialog.getByRole('button', { name: 'Supprimer définitivement' }).click();
  await expect(dialog.getByRole('alert')).toContainText('a de nouveau un propriétaire');
  await expect(dialog.getByRole('alert')).toContainText('Rien n’a été supprimé');
  await expect(dialog.getByRole('button', { name: 'Supprimer définitivement' })).toBeDisabled();
  await dialog.getByRole('button', { name: 'Annuler' }).click();
  await expect(page.getByRole('link', { name: /Ancien partenariat/ })).toBeVisible();
  await expect(page.getByRole('button', { name: /^Supprimer/ })).toHaveCount(0);
});

test('a long history is read page by page', async ({ page }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  const path = `/web/api/projects/${projectId(page)}`;
  for (let n = 0; n < 50; n++) expect(await elsewhere(page, 'PATCH', path, { name: `Refonte du site ${n}` })).toBe(204);
  const log = await history(page);
  const events = log.getByRole('listitem');
  await expect(events).toHaveCount(50);
  await expect(log).not.toContainText('a créé le projet');
  await page.getByRole('button', { name: 'Voir plus ancien' }).click();
  await expect(log).toContainText('Léa Martin a créé le projet.');
  expect(await events.count()).toBeGreaterThan(50);
  await expect(page.getByRole('button', { name: 'Voir plus ancien' })).toHaveCount(0);
  // The button is gone: the focus is on the first of what it brought.
  await expect(events.nth(50)).toBeFocused();
});
