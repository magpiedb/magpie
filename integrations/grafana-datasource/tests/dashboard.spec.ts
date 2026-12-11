import { expect, test } from '@grafana/plugin-e2e';

import { RANGE, screenshot, summary } from './env';

test.use({ viewport: { width: 1600, height: 1300 } });

test('the dashboard Agent traces loads every panel with no error, and a trace link opens the trace', async ({
  gotoDashboardPage,
  page,
}) => {
  const dashboardPage = await gotoDashboardPage({ uid: 'magpie-agent-traces', timeRange: RANGE });
  for (const title of [
    'Totals',
    'Cost per model per hour',
    'Tokens',
    'Error rate',
    'p95 duration of runs',
    'Runs and failed spans',
    'Slowest traces',
    'Failed traces',
  ]) {
    await expect(dashboardPage.getPanelByTitle(title).locator).toBeVisible();
  }
  await expect(page.getByRole('link', { name: summary.slowestTraceId }).first()).toBeVisible({ timeout: 30_000 });
  await expect(dashboardPage).toHavePanelErrors(0);
  await screenshot(page, 'dashboard');

  await page.getByRole('link', { name: summary.slowestTraceId }).first().click();
  await expect(page.getByText('invoke_agent support-agent').first()).toBeVisible({ timeout: 30_000 });
});
