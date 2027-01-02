import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { as, expect, signIn, test } from './server';

const sizes = { wide: { width: 1280, height: 800 }, phone: { width: 390, height: 844 } };
const hostile = /<img src=x onerror=alert\(1\)> W+ שלום עולם/;
const heading = (page: Page) => page.getByRole('heading', { level: 1 });
const open = async (page: Page, project: string) => {
  await page.getByRole('link', { name: project }).click();
  await expect(heading(page)).toHaveText(project);
};
const member = (page: Page, name: string | RegExp) => page.getByRole('region', { name: 'Membres' }).getByRole('listitem').filter({ hasText: name });

async function checked(page: Page, width: number): Promise<void> {
  const result = await new AxeBuilder({ page }).analyze();
  expect(result.violations).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
}

/** Every page, by the clicks that lead to it. */
const pages: Record<string, (page: Page) => Promise<unknown>> = {
  projects: async () => {},
  project: async (page) => {
    await open(page, 'Refonte du site');
    await page.getByRole('button', { name: 'Afficher l’historique' }).click();
  },
  'project-archived': (page) => open(page, 'Déménagement des bureaux'),
  account: (page) => page.goto('/account'),
  'admin-people': (page) => page.goto('/admin/people'),
  'admin-projects': (page) => page.goto('/admin/projects'),
  'admin-groups': (page) => page.goto('/admin/groups'),
  'admin-log': (page) => page.goto('/admin/log'),
  'not-found': (page) => page.goto('/projects/nothing-here'),
};

for (const colorScheme of ['light', 'dark'] as const) {
  for (const [size, viewport] of Object.entries(sizes)) {
    test(`every page, ${colorScheme}, ${size}: accessible, within its width, and nothing refused`, async ({ page }) => {
      await page.emulateMedia({ colorScheme });
      await page.setViewportSize(viewport);
      await as(page.context(), 'lea');
      await page.goto('/');
      await expect(heading(page)).toHaveText('Orbis');
      await checked(page, viewport.width);
      await signIn(page, 'lea');
      for (const [name, go] of Object.entries(pages)) {
        await test.step(name, async () => {
          await page.goto('/');
          await expect(heading(page)).toHaveText('Mes projets');
          await go(page);
          await expect(heading(page)).toBeVisible();
          await expect(page.getByText('Chargement…')).toHaveCount(0);
          await checked(page, viewport.width);
        });
      }
      await test.step('a dialog', async () => {
        await page.goto('/');
        await open(page, 'Refonte du site');
        await member(page, 'Bruno Petit').getByRole('button', { name: /Retirer/ }).click();
        await expect(page.getByRole('dialog')).toBeVisible();
        await checked(page, viewport.width);
      });
    });
  }
}

test('signing in from the button lands where one was going, and signing out leaves nothing', async ({ page }) => {
  await as(page.context(), 'lea');
  await page.goto('/admin/projects');
  await expect(page).toHaveTitle('Connexion · Orbis');
  await page.getByRole('link', { name: 'Se connecter' }).click();
  await expect(heading(page)).toHaveText('Projets');
  await expect(page).toHaveURL('/admin/projects');
  expect(await page.evaluate(() => localStorage.length + sessionStorage.length)).toBe(0);
  expect(await page.evaluate(() => document.cookie)).toBe('');

  await page.getByRole('button', { name: 'Se déconnecter' }).click();
  await expect(page).toHaveURL('/');
  await expect(page.getByRole('link', { name: 'Se connecter' })).toBeVisible();
  await page.goBack();
  await expect(page.getByRole('link', { name: 'Se connecter' })).toBeVisible();
});

test('somebody signed in is not shown the sign-in page', async ({ page }) => {
  await signIn(page, 'bruno');
  for (const path of ['/', '/sign-in-again', '/account']) {
    await page.goto(path);
    await expect(page.getByRole('button', { name: 'Se déconnecter' })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Se connecter' })).toHaveCount(0);
  }
  // The server's own address for signing in comes back to the pages.
  await page.goto('/sign-in?to=%2Faccount');
  await expect(heading(page)).toHaveText('Mon compte');
});

test('a connection that ends loses nothing that was typed', async ({ page, context }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  await page.getByRole('button', { name: 'Renommer' }).click();
  await page.getByLabel('Nom du projet').fill('Refonte du site public');
  await context.clearCookies({ name: '__Host-khairan-session' });
  await page.getByRole('button', { name: 'Enregistrer' }).click();
  const ended = page.getByRole('alert').filter({ hasText: 'Votre connexion a pris fin.' });
  await expect(ended).toBeVisible();
  await checked(page, 1280);
  await expect(page.getByLabel('Nom du projet')).toHaveValue('Refonte du site public');

  await ended.getByRole('button', { name: 'C’est fait' }).click();
  await expect(ended).toContainText('Vous n’êtes pas encore reconnecté.');
  const [other] = await Promise.all([context.waitForEvent('page'), ended.getByRole('link', { name: 'Se reconnecter' }).click()]);
  // Signed out there: the other tab shows the button, then comes back to the same place.
  await other.getByRole('link', { name: 'Se connecter' }).or(other.getByRole('button', { name: 'Se déconnecter' })).first().waitFor();
  await other.close();
  await ended.getByRole('button', { name: 'C’est fait' }).click();
  await expect(ended).toHaveCount(0);
  await page.getByRole('button', { name: 'Enregistrer' }).click();
  await expect(heading(page)).toHaveText('Refonte du site public');
});

test('somebody else signing in elsewhere changes nothing under the first one’s page', async ({ page, context }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  await page.getByRole('button', { name: 'Renommer' }).click();
  await page.getByLabel('Nom du projet').fill('Refonte du site public');
  // In another tab, on the same browser, Hugo takes Léa's place.
  await context.clearCookies({ name: '__Host-khairan-session' });
  const other = await context.newPage();
  await signIn(other, 'hugo');
  await page.getByRole('button', { name: 'Enregistrer' }).click();
  // Léa's page is read again, as Hugo's: nothing of hers is sent in his name.
  await expect(page.getByRole('alert')).toContainText('n’existe pas, ou vous n’y avez plus accès');
  await expect(page.getByText('Hugo Bernard')).toBeVisible();
});

test('creating, renaming, adding, changing a role and removing', async ({ page }) => {
  await signIn(page, 'lea');
  await page.getByRole('button', { name: 'Nouveau projet' }).click();
  await page.getByRole('dialog').getByLabel('Nom du projet').fill('Salon annuel');
  await page.keyboard.press('Enter');
  await expect(heading(page)).toHaveText('Salon annuel');
  await expect(heading(page)).toBeFocused();

  const search = page.getByRole('searchbox', { name: 'Nom ou adresse de la personne' });
  await search.fill('nad');
  await search.press('Enter');
  await expect(page.getByText('Personne ne correspond.')).toBeVisible();
  await search.fill('br');
  await search.press('Enter');
  await expect(page.getByText('Saisissez au moins 3 caractères.')).toBeVisible();
  await search.fill('bruno');
  await search.press('Enter');
  await page.getByRole('button', { name: 'Ajouter Bruno Petit' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Ajouter au projet' }).click();
  await expect(member(page, 'Bruno Petit')).toContainText('Lecteur');
  await expect(page.getByText('Déjà membre')).toBeVisible();

  await member(page, 'Bruno Petit').getByRole('button', { name: /Modifier le rôle/ }).click();
  await page.getByRole('dialog').getByRole('radio', { name: /Contributeur/ }).check();
  await page.getByRole('dialog').getByRole('button', { name: 'Enregistrer' }).click();
  await expect(member(page, 'Bruno Petit')).toContainText('Contributeur');

  // The safe button has the focus, and Escape gives it back to what opened the question.
  const remove = member(page, 'Bruno Petit').getByRole('button', { name: 'Retirer Bruno Petit' });
  await remove.click();
  const dialog = page.getByRole('dialog', { name: 'Retirer Bruno Petit du projet ?' });
  await expect(dialog.getByRole('button', { name: 'Annuler' })).toBeFocused();
  await expect(dialog).toContainText('supprimera les copies');
  await expect(dialog).toContainText('exporté ou copié n’est pas repris');
  await page.keyboard.press('Escape');
  await expect(remove).toBeFocused();
  await remove.click();
  await dialog.getByRole('button', { name: 'Retirer du projet' }).click();
  await expect(member(page, 'Bruno Petit')).toHaveCount(0);
  await expect(heading(page)).toBeFocused();

  await page.getByRole('button', { name: 'Afficher l’historique' }).click();
  const history = page.getByRole('region', { name: 'Historique' });
  await expect(history).toContainText('Léa Martin a retiré Bruno Petit du projet.');
  await expect(history).toContainText('Léa Martin a changé le rôle de Bruno Petit : Contributeur.');
  await expect(history).toContainText('Léa Martin a créé le projet.');

  // The last owner stays one, unless an administrator says otherwise.
  await member(page, 'Léa Martin').getByRole('button', { name: 'Quitter le projet' }).click();
  const leaving = page.getByRole('dialog');
  await leaving.getByRole('button', { name: 'Quitter le projet' }).click();
  await expect(leaving).toContainText('Le projet resterait sans propriétaire.');
  await leaving.getByRole('button', { name: 'Quitter quand même' }).click();
  await expect(heading(page)).toHaveText('Mes projets');
  await expect(page.getByRole('link', { name: 'Salon annuel' })).toHaveCount(0);
});

test('somebody who writes as soon as a page is there keeps the focus, however late the next frame', async ({ page }) => {
  await page.addInitScript(() => {
    const frame = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = (then) => window.setTimeout(() => frame(then), 700);
  });
  await signIn(page, 'lea');
  await page.getByRole('button', { name: 'Nouveau projet' }).click();
  await page.getByRole('dialog').getByLabel('Nom du projet').fill('Salon annuel');
  await page.keyboard.press('Enter');
  await expect(heading(page)).toHaveText('Salon annuel');
  const search = page.getByRole('searchbox', { name: 'Nom ou adresse de la personne' });
  await search.fill('br');
  // The late frame comes meanwhile: nothing to wait for says so.
  await page.waitForTimeout(1_200);
  await expect(search).toBeFocused();
});

test('a reader sees the project and may only leave it; a member is offered no administration', async ({ page }) => {
  await signIn(page, 'chloe');
  await expect(page.getByRole('link', { name: 'Administration' })).toHaveCount(0);
  await open(page, 'Refonte du site');
  await expect(page.getByRole('button', { name: 'Renommer' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: /Retirer|Modifier le rôle/ })).toHaveCount(0);
  await expect(page.getByRole('heading', { name: 'Historique' })).toHaveCount(0);
  await expect(page.getByRole('heading', { name: 'Ajouter une personne' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Quitter le projet' })).toBeVisible();
  for (const path of ['/admin/people', '/admin/projects']) {
    await page.goto(path);
    await expect(page.getByRole('alert')).toContainText('Vous n’avez pas, ou plus, le droit');
    await expect(page.getByRole('listitem').filter({ hasText: 'Hugo' })).toHaveCount(0);
  }
});

test('an administrator manages a project without being in it, and joining it is seen', async ({ page }) => {
  await signIn(page, 'lea', '/admin/projects');
  await expect(page.getByText('Ce rôle ne vous ouvre aucune réunion.')).toBeVisible();
  const orphan = page.getByRole('link', { name: /Ancien partenariat/ });
  await expect(orphan).toContainText('Sans propriétaire');
  await page.getByRole('link', { name: /Recrutement 2027/ }).click();
  await expect(page.getByText('sans accès à ses réunions')).toBeVisible();
  await expect(member(page, hostile)).toBeVisible();
  await page.getByRole('button', { name: 'Rejoindre le projet' }).click();
  await expect(page.getByRole('dialog')).toContainText('Les propriétaires du projet verront');
  await page.getByRole('dialog').getByRole('button', { name: 'Rejoindre', exact: true }).click();
  await expect(member(page, 'Léa Martin')).toContainText('A rejoint comme administrateur');
});

test('an archived project says so, and what it means', async ({ page }) => {
  await signIn(page, 'hugo');
  const row = page.getByRole('link', { name: /Déménagement des bureaux/ });
  await expect(row).toContainText('Archivé');
  await expect(row).toContainText('ne reçoit plus rien de nouveau');
  await row.click();
  await expect(page.getByText('Ce projet est archivé')).toContainText('rien de nouveau n’y entre');
});

test('names from outside are text, on one line, cut, and an address may be missing', async ({ page }) => {
  await page.setViewportSize(sizes.phone);
  await signIn(page, 'lea', '/admin/people');
  const row = page.getByRole('listitem').filter({ hasText: hostile });
  await expect(row).toContainText('Sans adresse');
  const name = row.locator('bdi');
  expect((await name.boundingBox())!.height).toBeLessThan(30);
  await expect(name).toHaveAttribute('title', hostile);
  await expect(page.locator('main img')).toHaveCount(0);
  await checked(page, 390);
  await row.getByRole('button', { name: /Fermer le compte/ }).click();
  await checked(page, 390);
  await page.getByRole('dialog').getByRole('button', { name: 'Fermer le compte' }).click();
  await expect(row).toContainText('Compte fermé');

  await page.getByRole('searchbox').fill('lea');
  await expect(page.getByRole('status').filter({ hasText: '1 personne' })).toBeVisible();
});

test('a connected device and another browser are ended', async ({ page }) => {
  await signIn(page, 'lea', '/account');
  await page.getByRole('button', { name: 'Déconnecter Khairan (macOS)' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Déconnecter' }).click();
  await expect(page.getByText('Aucun appareil connecté.')).toBeVisible();
  const browsers = page.getByRole('region', { name: 'Navigateurs connectés' }).getByRole('listitem');
  const others = browsers.filter({ hasNotText: 'Ce navigateur' });
  const before = await others.count();
  expect(before).toBeGreaterThan(0);
  await others.first().getByRole('button').click();
  await page.getByRole('dialog').getByRole('button', { name: 'Déconnecter' }).click();
  await expect(others).toHaveCount(before - 1);
  await browsers.filter({ hasText: 'Ce navigateur' }).getByRole('button').click();
  await page.getByRole('dialog').getByRole('button', { name: 'Déconnecter' }).click();
  await expect(page.getByRole('link', { name: 'Se connecter' })).toBeVisible();
});

test('the keyboard reaches everything, and a page change takes the focus', async ({ page, browserName }) => {
  await signIn(page, 'lea');
  // WebKit, as Safari, keeps Tab for the fields: with Option it goes to links and buttons too.
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await page.keyboard.press(tab);
  await expect(page.getByRole('link', { name: 'Aller au contenu' })).toBeFocused();
  const press = async (name: string | RegExp) => {
    for (let i = 0; i < 40; i++) {
      await page.keyboard.press(tab);
      const focused = page.locator(':focus');
      if (await focused.and(page.getByRole('link', { name }).or(page.getByRole('button', { name }))).count()) return;
    }
    throw new Error(`the keyboard does not reach ${name}`);
  };
  await press('Mon compte');
  await page.keyboard.press('Enter');
  await expect(heading(page)).toBeFocused();
  await expect(page).toHaveTitle('Mon compte · Orbis');
  // The list comes after the heading: Tab would go round a page without it.
  await expect(page.getByRole('button', { name: 'Déconnecter Khairan (macOS)' })).toBeVisible();
  await press('Déconnecter Khairan (macOS)');
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog').getByRole('button', { name: 'Annuler' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Déconnecter Khairan (macOS)' })).toBeFocused();
});

test('a phone has a menu, not a column', async ({ page }) => {
  await page.setViewportSize(sizes.phone);
  await signIn(page, 'lea');
  const menu = page.getByRole('button', { name: 'Menu' });
  await expect(page.getByRole('link', { name: 'Mon compte' })).toBeHidden();
  await menu.click();
  await expect(menu).toHaveAttribute('aria-expanded', 'true');
  await checked(page, 390);
  await page.keyboard.press('Escape');
  await expect(menu).toBeFocused();
  await menu.click();
  await page.getByRole('link', { name: 'Mon compte' }).click();
  await expect(heading(page)).toHaveText('Mon compte');
  await expect(menu).toHaveAttribute('aria-expanded', 'false');
});

test('too many searches are said, with what to do', async ({ page }) => {
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  await page.route('**/web/api/people?*', (route) =>
    route.fulfill({ status: 429, headers: { 'Retry-After': '120' }, json: { error: { code: 'rate_limited', message: '' } } }),
  );
  const search = page.getByRole('searchbox', { name: 'Nom ou adresse de la personne' });
  await search.fill('hugo');
  await search.press('Enter');
  await expect(page.getByRole('alert')).toContainText('Patientez 2 minutes');
});

test('the language follows the browser, and a choice is kept', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
  await page.getByLabel('Langue').selectOption('en');
  await page.reload();
  await expect(page.getByRole('link', { name: 'Sign in' })).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('lang', 'en');
  await page.getByLabel('Language').selectOption('auto');
  await expect(page.getByRole('link', { name: 'Se connecter' })).toBeVisible();
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});

test('the theme follows the system, and a choice is kept', async ({ page }) => {
  const background = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  await page.emulateMedia({ colorScheme: 'light' });
  await page.goto('/');
  const light = await background();
  await page.getByLabel('Apparence').selectOption('dark');
  expect(await background()).not.toBe(light);
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await page.getByLabel('Apparence').selectOption('auto');
  expect(await background()).toBe(light);
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});

test('an English browser reads English', async ({ browser, server }) => {
  const context = await browser.newContext({ locale: 'en-GB', baseURL: server });
  const page = await context.newPage();
  await page.goto('/');
  await expect(page.getByRole('link', { name: 'Sign in' })).toBeVisible();
  await context.close();
});

test('a violation of the policy would be seen', async ({ page, complaints }) => {
  await page.goto('/');
  await page.evaluate(() => {
    const image = new Image();
    image.src = 'https://elsewhere.orbis.example/pixel.png';
    document.body.append(image);
  });
  await expect.poll(() => complaints.length).toBeGreaterThan(0);
  complaints.length = 0;
});

test('a closed account is opened again, and the person finds their projects', async ({ page, browser, server }) => {
  await signIn(page, 'lea', '/admin/people');
  const row = page.getByRole('listitem').filter({ hasText: 'Emma Leroy' });
  await expect(row).toContainText('Compte fermé');
  await row.getByRole('button', { name: 'Rouvrir le compte d’Emma Leroy' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText('Cette personne pourra de nouveau se connecter');
  await expect(dialog).toContainText('Elle retrouvera son rôle sur 1 projet.');
  await checked(page, 1280);
  await dialog.getByRole('button', { name: 'Rouvrir le compte' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(row).not.toContainText('Compte fermé');
  await expect(row).toBeFocused();

  // And closing says who can undo it.
  await row.getByRole('button', { name: 'Fermer le compte d’Emma Leroy' }).click();
  await expect(dialog).toContainText('Un administrateur peut rouvrir le compte.');
  await dialog.getByRole('button', { name: 'Annuler' }).click();

  const context = await browser.newContext({ locale: 'fr-FR', baseURL: server });
  const emma = await context.newPage();
  await signIn(emma, 'emma');
  await expect(emma.getByRole('link', { name: 'Ancien partenariat' })).toBeVisible();
  await context.close();
});

test('opening an account again reads in English, and on a phone', async ({ browser, server }) => {
  const context = await browser.newContext({ locale: 'en-GB', baseURL: server, viewport: sizes.phone });
  const page = await context.newPage();
  await signIn(page, 'lea', '/admin/people');
  await page.getByRole('button', { name: 'Reopen the account of Emma Leroy' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText('This person will be able to sign in again');
  await checked(page, 390);
  await dialog.getByRole('button', { name: 'Reopen the account' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'The account was reopened.' })).toBeVisible();
  await context.close();
});

test('the notice is shown at the first sign-in until it is read, and stays under the account', async ({ page }) => {
  const notice = page.getByRole('region', { name: 'Ce que ce serveur garde et montre' });
  for (const [colorScheme, width] of [['light', 1280], ['dark', 390]] as const) {
    await page.emulateMedia({ colorScheme });
    await page.setViewportSize({ width, height: 844 });
    await signIn(page, 'nadia');
    await expect(notice).toBeVisible();
    // What a closed account leaves behind.
    for (const said of ['par vous ou par quelqu’un d’autre', 'dans son modèle', 'un nom d’expéditeur', 'les déplacer dans un autre projet', 'sauvegardes']) await expect(notice).toContainText(said);
    await checked(page, width);
    // Informs, and asks for no consent.
    await expect(notice.getByRole('checkbox')).toHaveCount(0);
    await page.context().clearCookies();
  }

  await signIn(page, 'nadia');
  await notice.getByRole('button', { name: 'J’ai lu' }).click();
  await expect(notice).toHaveCount(0);
  await expect(heading(page)).toBeFocused();
  await page.reload();
  await expect(heading(page)).toHaveText('Mes projets');
  await expect(notice).toHaveCount(0);

  await page.goto('/account');
  await expect(notice).toBeVisible();
  await expect(notice.getByRole('button')).toHaveCount(0);
  await checked(page, 390);
});

test('a group chosen by an administrator opens a project to those the directory puts in it', async ({ page }) => {
  await signIn(page, 'lea');
  await page.goto('/admin/groups');
  await expect(heading(page)).toHaveText('Groupes');
  const add = async () => {
    await page.getByLabel('Valeur envoyée par l’annuaire').fill('orbis-design');
    await page.getByLabel('Nom affiché').fill('Équipe design');
    await page.getByRole('button', { name: 'Ajouter le groupe' }).click();
  };
  await add();
  const chosen = page.getByRole('listitem').filter({ hasText: 'Équipe design' });
  await expect(chosen).toContainText('orbis-design');
  await expect(chosen).toContainText('0 personne connue');
  await expect(chosen).toContainText('ou la valeur n’est pas celle que l’annuaire envoie');
  await add();
  await expect(page.getByRole('alert')).toContainText('déjà dans la liste');

  await page.goto('/');
  await open(page, 'Refonte du site');
  const groups = page.getByRole('region', { name: 'Groupes' });
  await groups.getByLabel('Groupe à ajouter').selectOption({ label: 'Équipe design' });
  await groups.getByRole('button', { name: 'Ajouter' }).click();
  await page.getByRole('dialog').getByRole('radio', { name: /Contributeur/ }).check();
  await page.getByRole('dialog').getByRole('button', { name: 'Ajouter au projet' }).click();
  await expect(groups.getByRole('listitem')).toContainText('Équipe design');
  await checked(page, sizes.wide.width);

  // Hugo is in the group at the provider: signing in is what tells the server.
  await page.context().clearCookies();
  await signIn(page, 'hugo');
  await open(page, 'Refonte du site');
  const hugo = member(page, 'Hugo');
  await expect(hugo).toContainText('Par le groupe Équipe design');
  await expect(hugo.getByRole('button', { name: /Quitter|Retirer/ })).toHaveCount(0);
  await expect(groups.getByRole('listitem')).toContainText('Hugo');

  await page.context().clearCookies();
  await signIn(page, 'lea');
  await open(page, 'Refonte du site');
  // A role by name under the group's: both are said, and removing the first says what stays.
  await hugo.getByRole('button', { name: 'Modifier le rôle de Hugo' }).click();
  await page.getByRole('dialog').getByRole('radio', { name: /Lecteur/ }).check();
  await page.getByRole('dialog').getByRole('button', { name: 'Enregistrer' }).click();
  await expect(hugo).toContainText('À son nom : Lecteur. Par le groupe Équipe design : Contributeur.');
  await hugo.getByRole('button', { name: /^Retirer Hugo/ }).click();
  await expect(page.getByRole('dialog')).toContainText('reste membre par le groupe Équipe design, avec le rôle Contributeur');
  // A page that is behind is told that a group gives the role.
  await page.route('**/members/*', (route) => route.fulfill({ status: 409, json: { error: { code: 'through_group', message: '' } } }), { times: 1 });
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer du projet' }).click();
  await expect(page.getByRole('alert')).toContainText('le groupe Équipe design');
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer du projet' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(hugo).not.toContainText('À son nom');
  await expect(hugo).toContainText('Contributeur');

  await groups.getByRole('button', { name: 'Retirer le rôle du groupe Équipe design' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer le rôle' }).click();
  await expect(groups.getByRole('listitem')).toHaveCount(0);
  await expect(member(page, 'Hugo')).toHaveCount(0);

  await page.goto('/admin/groups');
  await chosen.getByRole('button', { name: 'Renommer Équipe design' }).click();
  await page.getByRole('dialog').getByLabel('Nom affiché').fill('Studio');
  await page.getByRole('dialog').getByRole('button', { name: 'Enregistrer' }).click();
  await page.getByRole('button', { name: 'Retirer Studio' }).click();
  await expect(page.getByRole('dialog')).toContainText('aucun projet');
  await page.getByRole('dialog').getByRole('button', { name: 'Retirer de la liste' }).click();
  await expect(page.getByRole('listitem').filter({ hasText: 'orbis-design' })).toHaveCount(0);
});
