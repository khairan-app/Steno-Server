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
    locale: 'fr-FR',
    // The made-up identity provider is on this computer, under a certificate of its own.
    ignoreHTTPSErrors: true,
  },
  // Each engine finds it its own way; WebKit's is a proxy (`e2e/server.ts`).
  projects: [
    { name: 'chromium', use: { ...devices['Desktop Chrome'], launchOptions: { args: ['--host-resolver-rules=MAP id.orbis.example 127.0.0.1'] } } },
    { name: 'firefox', use: { ...devices['Desktop Firefox'], launchOptions: { firefoxUserPrefs: { 'network.dns.localDomains': 'id.orbis.example' } } } },
    { name: 'webkit', use: { ...devices['Desktop Safari'] } },
  ],
});
