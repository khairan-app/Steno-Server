import AxeBuilder from '@axe-core/playwright';
import { expect, test } from './server';

const sizes = { wide: { width: 1280, height: 800 }, phone: { width: 390, height: 844 } };
const pages = { 'sign-in': '/', 'not-found': '/projects/nothing-here' };

for (const [name, path] of Object.entries(pages)) {
  for (const colorScheme of ['light', 'dark'] as const) {
    for (const [size, viewport] of Object.entries(sizes)) {
      test(`${name}, ${colorScheme}, ${size}: accessible, within its width, and nothing refused`, async ({ page }) => {
        await page.emulateMedia({ colorScheme });
        await page.setViewportSize(viewport);
        await page.goto(path);
        await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
        if (name === 'sign-in') await expect(page.getByRole('heading', { level: 1 })).toHaveText('Orbis');
        const result = await new AxeBuilder({ page }).analyze();
        expect(result.violations).toEqual([]);
        expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(viewport.width);
      });
    }
  }
}

test('the button leads to the sign-in of the server, and the keyboard reaches it first', async ({ page }) => {
  await page.goto('/');
  await expect(page).toHaveTitle('Connexion · Orbis');
  await page.keyboard.press('Tab');
  const button = page.getByRole('link', { name: 'Se connecter' });
  await expect(button).toBeFocused();
  await expect(button).toHaveAttribute('href', '/sign-in?to=%2F');
});

test('a name from outside is shown as text, on one line, cut', async ({ page }) => {
  const hostile = `<img src=x onerror=alert(1)> ${'W'.repeat(120)} שלום`;
  await page.route('**/api/v1/server', (route) => route.fulfill({ json: { name: hostile } }));
  await page.setViewportSize(sizes.phone);
  await page.goto('/');
  const heading = page.getByRole('heading', { level: 1 });
  await expect(heading).toHaveText(hostile);
  expect((await heading.boundingBox())!.height).toBeLessThan(45);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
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
