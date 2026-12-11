import type { PluginOptions } from '@grafana/plugin-e2e';
import { defineConfig } from '@playwright/test';
import baseConfig from './.config/playwright.config';

/**
 * Read environment variables from file.
 * https://github.com/motdotla/dotenv
 */
// require('dotenv').config();

/**
 * See https://playwright.dev/docs/test-configuration.
 */
export default defineConfig<PluginOptions>(baseConfig, {
  // A failed test keeps a screenshot and a trace of the page in test-results/ (e2e/run.sh runs them).
  use: { screenshot: 'only-on-failure', trace: 'retain-on-failure' },
});
