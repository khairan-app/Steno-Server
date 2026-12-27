import { defineConfig, devices } from '@playwright/test';

// The tests drive the real service (`e2e/server.ts`), one for each test.
export default defineConfig({
  testDir: 'e2e',
  globalSetup: './e2e/build.ts',
  fullyParallel: true,
  workers: 2,
  forbidOnly: !!process.env.CI,
  timeout: 30_000,
  reporter: 'list',
  use: {
    ...devices['Desktop Chrome'],
    locale: 'fr-FR',
    // The made-up identity provider is on this computer, under a certificate of its own.
    ignoreHTTPSErrors: true,
    launchOptions: { args: ['--host-resolver-rules=MAP id.orbis.example 127.0.0.1'] },
  },
});
