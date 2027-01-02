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

test('an administrator erases the name of somebody who left, and withdraws what they shared', async ({ page }) => {
  await signIn(page, 'lea', '/admin/people');
  const line = page.getByRole('listitem').filter({ hasText: 'Emma Leroy' });
  const dialog = page.getByRole('dialog');
  const fits = async () => expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
  await page.setViewportSize({ width: 390, height: 800 });
  await fits();

  // Both are offered on a closed account only.
  await expect(page.getByRole('button', { name: /^Effacer son nom/ })).toHaveCount(1);
  await expect(page.getByRole('button', { name: /^Retirer tout ce que/ })).toHaveCount(1);
  const id = await line.getAttribute('id');
  const offer = line.getByRole('button', { name: 'Effacer son nom : Emma Leroy' });
  await offer.focus();
  await page.keyboard.press('Enter');
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  for (const said of ['« ancien membre »', 'sans propriétaire', 'par cette personne ou par quelqu’un d’autre', 'dans son modèle', 'un nom d’expéditeur', 'sauvegardes', 'revenir en arrière']) await expect(dialog).toContainText(said);
  const confirm = dialog.getByRole('button', { name: 'Effacer définitivement' });
  await expect(confirm).toBeDisabled();
  await dialog.getByLabel('Pour confirmer, saisissez le nom de la personne').fill('Emma');
  await expect(confirm).toBeDisabled();
  await accessible(page);
  await fits();
  await page.keyboard.press('Escape');
  await expect(offer).toBeFocused();

  await offer.click();
  await dialog.getByLabel('Pour confirmer, saisissez le nom de la personne').fill('Emma Leroy');
  await confirm.click();
  const erased = page.locator(`#${id}`);
  await expect(erased).toBeFocused();
  await expect(erased).toContainText('ancien membre');
  await expect(erased).toContainText(id!.replace('person-', ''));
  await expect(page.getByText('Emma Leroy')).toHaveCount(0);
  // Nothing opens it: only what was shared is left to withdraw.
  await expect(erased.getByRole('button')).toHaveCount(1);
  await accessible(page);
  await fits();

  const withdraw = erased.getByRole('button', { name: 'Retirer tout ce que cette personne a partagé : ancien membre' });
  await withdraw.click();
  await expect(page.getByRole('dialog', { name: 'Retirer tout ce que cette personne a partagé ?' })).toContainText('À retirer : 1 réunion, dans 1 projet');
  await expect(dialog).toContainText('ou son modèle (ses réglages et son contexte), que cette personne l’ait envoyé ou non');
  await accessible(page);
  await fits();
  await dialog.getByRole('button', { name: 'Retirer définitivement' }).click();
  await expect(page.getByText('1 réunion retirée.')).toBeAttached();
  await expect(withdraw).toBeFocused();

  await withdraw.click();
  await expect(dialog).toContainText('plus de réunion partagée');
  await expect(dialog).toContainText('ou son modèle (ses réglages et son contexte), que cette personne l’ait envoyé ou non');
  await expect(dialog.getByRole('button', { name: 'Retirer définitivement' })).toBeDisabled();
  await page.keyboard.press('Escape');

  // The log says it without the name.
  await page.goto('/admin/log');
  await expect(page.getByText('Léa Martin a effacé le nom et l’adresse d’une personne : ancien membre.')).toBeVisible();
  await expect(page.getByText('Emma Leroy')).toHaveCount(0);
});

test('an English browser is told of a former member', async ({ browser, server }) => {
  const context = await browser.newContext({ locale: 'en-GB', baseURL: server });
  const page = await context.newPage();
  await signIn(page, 'lea', '/admin/people');
  await page.getByRole('button', { name: 'Erase their name: Emma Leroy' }).click();
  const dialog = page.getByRole('dialog', { name: 'Erase the name of Emma Leroy?' });
  await dialog.getByLabel('To confirm, type the name of the person').fill('Emma Leroy');
  await dialog.getByRole('button', { name: 'Erase for good' }).click();
  await expect(page.getByRole('listitem').filter({ hasText: 'former member' })).toBeFocused();
  await context.close();
});
