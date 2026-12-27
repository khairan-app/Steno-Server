import { defineConfig, devices } from '@playwright/test';

// The tests drive the real binary (`e2e/server.ts`), one for each worker.
export default defineConfig({
  testDir: 'e2e',
  fullyParallel: true,
  workers: 2,
  forbidOnly: !!process.env.CI,
  timeout: 15_000,
  reporter: 'list',
  use: { ...devices['Desktop Chrome'], locale: 'fr-FR' },
});
