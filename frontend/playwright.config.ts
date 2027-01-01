import { defineConfig, devices } from '@playwright/test';
import type { Options } from './e2e/fixtures';

const desktop = devices['Desktop Chrome'];

export default defineConfig<Options>({
  testDir: 'e2e',
  globalSetup: './e2e/server.ts',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  // A test that only passes the second time hides a problem.
  retries: 0,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
  use: { actionTimeout: 15_000, trace: 'retain-on-failure', screenshot: 'only-on-failure' },
  projects: [
    { name: 'french', use: { ...desktop, language: 'fr', locale: 'fr' } },
    { name: 'english', use: { ...desktop, language: 'en', locale: 'en' } },
    // Movements, drags and scrolling are not played the same way by all browsers.
    {
      name: 'firefox',
      testMatch: [
        'shelves.spec.ts',
        'drag.spec.ts',
        'reload.spec.ts',
        'choosing.spec.ts',
        'hidden.spec.ts',
      ],
      use: { ...devices['Desktop Firefox'], language: 'en', locale: 'en' },
    },
    { name: 'mobile', use: { ...devices['Pixel 7'], language: 'fr', locale: 'fr' } },
  ],
});
