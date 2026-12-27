// The pictures a review looks at. Not a test: run with SCREENSHOTS=<folder>.
import { expect, test } from './server';

const folder = process.env.SCREENSHOTS;
const pages = { 'sign-in': '/', 'not-found': '/projects/nothing-here' };

test.skip(!folder, 'set SCREENSHOTS to the folder to write to');

for (const [name, path] of Object.entries(pages)) {
  for (const colorScheme of ['light', 'dark'] as const) {
    for (const width of [1280, 390]) {
      test(`${name} ${colorScheme} ${width}`, async ({ page }) => {
        await page.emulateMedia({ colorScheme });
        await page.setViewportSize({ width, height: width === 390 ? 844 : 800 });
        await page.goto(path);
        if (name === 'sign-in') await expect(page.getByRole('heading', { level: 1 })).toHaveText('Orbis');
        await page.screenshot({ path: `${folder}/${name}-${colorScheme}-${width}.png`, fullPage: true });
      });
    }
  }
}
