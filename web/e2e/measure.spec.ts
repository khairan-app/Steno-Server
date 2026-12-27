// What the lists hold up to: 2,000 people and 500 projects. Not a test: run with MEASURE=1.
import { expect, signIn, test } from './server';

test.skip(!process.env.MEASURE, 'set MEASURE=1 to measure the lists');
test.use({ seed: 'large' });
test.setTimeout(300_000);

test('opening and filtering the lists', async ({ page }) => {
  await signIn(page, 'lea');
  for (const [path, filter, counted, typed] of [
    ['/', 'Filtrer les projets', 'projet', 'Projet 499'],
    ['/admin/projects', 'Filtrer les projets', 'projet', 'Projet 499'],
    ['/admin/people', 'Filtrer les personnes', 'personne', 'Personne 1500'],
  ]) {
    await page.goto('/account');
    await expect(page.getByRole('region', { name: 'Appareils connectés' })).toBeVisible();
    let from = Date.now();
    // A page change, as a link makes it.
    await page.evaluate((to) => {
      history.pushState(null, '', to);
      dispatchEvent(new PopStateEvent('popstate'));
    }, path);
    await expect(page.locator('ul.rows > li').first()).toBeVisible();
    const open = Date.now() - from;
    from = Date.now();
    await page.getByRole('searchbox', { name: filter }).fill(typed);
    await expect(page.getByRole('status').filter({ hasText: `1 ${counted}` })).toBeVisible();
    console.log(`${path}: open ${open} ms, filter ${Date.now() - from} ms`);
  }
});
