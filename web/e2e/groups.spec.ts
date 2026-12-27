// What a role given to a group changes on a project's page, where the group is large or is the
// only thing that gives one their own role.

import { expect, signIn, test } from './server';

test.use({ seed: 'crowd' });

test('a project of many members shows the first ones, and finds the others', async ({ page }) => {
  await signIn(page, 'lea');
  await page.getByRole('link', { name: 'Grand projet' }).click();
  const members = page.getByRole('region', { name: /^Membres/ });
  const rows = members.getByRole('listitem');
  await expect(rows).toHaveCount(100);
  await expect(members.getByRole('status')).toHaveText('151 personnes');
  await members.getByRole('button', { name: 'Afficher la suite' }).click();
  await expect(rows).toHaveCount(151);

  // A question asked about somebody the filter found is about them.
  await members.getByRole('searchbox', { name: 'Filtrer les membres' }).fill('personne 0149');
  await expect(rows).toHaveCount(1);
  await rows.getByRole('button', { name: 'Modifier le rôle de Personne 0149' }).click();
  await page.getByRole('dialog').getByRole('radio', { name: /Contributeur/ }).check();
  await page.getByRole('dialog').getByRole('button', { name: 'Enregistrer' }).click();
  await expect(rows).toContainText('À son nom : Contributeur.');
  await rows.getByRole('button', { name: 'Retirer Personne 0149' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer du projet' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(rows).not.toContainText('À son nom');

  // A small project keeps its page as it is.
  await page.getByRole('link', { name: '← Mes projets' }).click();
  await page.getByRole('link', { name: 'Budget' }).click();
  await expect(rows).toHaveCount(2);
  await expect(members.getByRole('searchbox')).toHaveCount(0);
});

test('an owner by a group alone is told what they lose with its role, and leaves the page', async ({ page }) => {
  await signIn(page, 'hugo');
  await page.getByRole('link', { name: 'Budget' }).click();
  const groups = page.getByRole('region', { name: 'Groupes' });
  const dialog = page.getByRole('dialog');
  await groups.getByRole('button', { name: 'Modifier le rôle du groupe Équipe design' }).click();
  await expect(dialog).not.toContainText('Vous tenez');
  await dialog.getByRole('radio', { name: /Lecteur/ }).check();
  await expect(dialog).toContainText('Vous tenez votre rôle de ce groupe : il deviendra « Lecteur ».');
  await dialog.getByRole('button', { name: 'Annuler' }).click();

  await groups.getByRole('button', { name: 'Retirer le rôle du groupe Équipe design' }).click();
  await expect(dialog).toContainText('Vous tenez votre rôle de ce groupe : vous ne serez plus membre de ce projet.');
  await dialog.getByRole('button', { name: 'Retirer le rôle' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Mes projets');
  await expect(page.getByRole('link', { name: 'Budget' })).toHaveCount(0);
});
