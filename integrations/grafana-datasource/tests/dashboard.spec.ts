import { expect, test } from '@grafana/plugin-e2e';
import type { Page } from '@playwright/test';

import { RANGE, reviewShot, rootName, screenshot, summary } from './env';

// The width of the designs of the three dashboards.
test.use({ viewport: { width: 1440, height: 900 } });

// The menu closed, as in the designs (Grafana keeps its state in the browser).
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => window.localStorage.setItem('grafana.navigation.docked', 'false'));
});

/** The agent as the tables show it: the root span name after "invoke_agent ". */
const agent = (name: string) => name.replace(/^invoke_agent /, '');
/** A step as the dashboards show it ("tool: web_fetch", "llm: model-alpha"): the value mapping STEP_NAME of scripts/gen-dashboards.py. */
const step = (name: string) =>
  name
    .replace(/^execute_tool (.+)$/, 'tool: $1')
    .replace(/^(?:chat|text_completion|generate_content) (.+)$/, 'llm: $1');
const newestFailed = [...summary.list].filter((t) => t.failed).sort((a, b) => b.start - a.start)[0];
const costliestAgent = Object.entries(summary.byAgent).sort((a, b) => b[1].costNanos - a[1].costNanos)[0][0];

/**
 * A number tile by its name. A tile has no panel title (D511): its name is in the tile, over the number. A chart or a
 * table can have the same name as its title: a tile has no header with it.
 */
const tile = (page: Page, name: string) =>
  page
    .locator('[data-viz-panel-key]')
    .filter({ has: page.getByText(name, { exact: true }) })
    .filter({ hasNot: page.getByTestId(`data-testid Panel header ${name}`) });

/**
 * The number tiles (lit number + line): a tile draws a line (a canvas) only when its number is a sum of bars, the
 * rule of TestDashboardTiles; the others show the number alone.
 */
async function expectTiles(page: Page, tiles: Array<[string, boolean]>) {
  for (const [name, line] of tiles) {
    await expect(tile(page, name), `${name}: one tile`).toHaveCount(1, { timeout: 30_000 });
    const canvas = tile(page, name).locator('canvas');
    if (line) {
      await expect(canvas.first(), `${name}: a line`).toBeVisible({ timeout: 30_000 });
    } else {
      await expect(canvas, `${name}: no line`).toHaveCount(0);
    }
  }
}

/**
 * A tile has no title, so Grafana shows its header on hover: the menu and the (i) of the description must be there.
 */
async function expectHoverHeader(page: Page, name: string, description: string) {
  const t = tile(page, name);
  await t.hover();
  const header = t.getByTestId('data-testid hover-header-container');
  await expect(header, `${name}: the header on hover`).toBeVisible();
  await expect(header.getByTestId('panel-menu-button'), `${name}: the menu`).toBeVisible();
  await header.locator('svg').first().hover();
  await expect(page.getByRole('tooltip'), `${name}: the description`).toContainText(description);
}

test('the dashboard Magpie — Overview loads every panel with no error, and a trace link opens the trace', async ({
  gotoDashboardPage,
  page,
}) => {
  const dashboardPage = await gotoDashboardPage({ uid: 'magpie-overview', timeRange: RANGE });
  for (const title of ['Cost by model', 'Error rate', 'p95 run time', 'Failed runs', 'Slowest runs']) {
    await expect(dashboardPage.getPanelByTitle(title).locator.first()).toBeVisible();
  }
  await expect(page.getByRole('link', { name: newestFailed.traceId }).first()).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole('link', { name: summary.slowestTraceId }).first()).toBeVisible({ timeout: 30_000 });
  await expect(dashboardPage).toHavePanelErrors(0);
  await expectTiles(page, [
    ['Runs', true],
    ['Failed runs', true],
    ['Error rate', false],
    ['p95 run time', false],
    ['Tokens', true],
    ['Cost', true],
  ]);
  // The sums of the bars are the sent numbers.
  await expect(tile(page, 'Runs')).toContainText(String(summary.traces));
  await expect(tile(page, 'Failed runs')).toContainText(String(summary.failedTraces));
  await screenshot(page, 'dashboard-overview');
  await expectHoverHeader(page, 'Runs', 'The line: runs per bar.');
  await reviewShot(page, 'overview-tiles-hover', { x: 0, y: 140, width: 1440, height: 170 });
  await page.mouse.move(0, 0);

  // The trace ID is cut to the width of its column, as in the design: click its visible start (its middle is
  // under the next cell, where Playwright clicks by default).
  await page
    .getByRole('link', { name: summary.slowestTraceId })
    .first()
    .click({ position: { x: 12, y: 6 } });
  await expect(page.getByText(rootName(summary.slowestTraceId)).first()).toBeVisible({ timeout: 30_000 });
});

test('the dashboard Magpie — Cost loads every panel with no error, with the agents by cost', async ({
  gotoDashboardPage,
  page,
}) => {
  const dashboardPage = await gotoDashboardPage({ uid: 'magpie-cost', timeRange: RANGE });
  for (const title of [
    'Unit cost, vs yesterday',
    'Cost per hour, by model',
    'Cost by agent',
    'Most expensive runs',
    'Tokens per hour',
  ]) {
    await expect(dashboardPage.getPanelByTitle(title).locator).toBeVisible();
  }
  const byAgent = dashboardPage.getPanelByTitle('Cost by agent').locator;
  // The most expensive agent is the first row, shown without "invoke_agent ".
  await expect(byAgent.getByRole('row').nth(1)).toContainText(agent(costliestAgent), { timeout: 30_000 });
  await expect(dashboardPage.getPanelByTitle('Most expensive runs').locator.getByRole('link').first()).toBeVisible();
  await expect(dashboardPage).toHavePanelErrors(0);
  await expectTiles(page, [['Spend in range', true]]);
  await expect(dashboardPage.getPanelByTitle('Unit cost, vs yesterday').locator.locator('canvas')).toHaveCount(0);
  // The made-up runs are all of the last hours: the day before has none. "no runs" is not a change (green down,
  // orange up): it has the colour of the neutral numbers of the tile ("0.0022" of "$0.0022").
  const unitCost = dashboardPage.getPanelByTitle('Unit cost, vs yesterday').locator.first();
  const neutral = await unitCost
    .getByText(/^0\.\d+$/)
    .first()
    .evaluate((e) => getComputedStyle(e).color);
  await expect(unitCost.getByText('no runs', { exact: true })).toHaveCSS('color', neutral);
  await screenshot(page, 'dashboard-cost');
});

test('the dashboard Magpie — On-call loads every panel with no error, and shows the failed step and its error', async ({
  gotoDashboardPage,
  page,
}) => {
  const dashboardPage = await gotoDashboardPage({ uid: 'magpie-oncall', timeRange: RANGE });
  for (const title of [
    'Failed runs, newest first',
    'Error rate, with the alert line',
    'Failures by step',
    'Slowest steps (p95)',
  ]) {
    await expect(dashboardPage.getPanelByTitle(title).locator).toBeVisible();
  }
  const failed = dashboardPage.getPanelByTitle('Failed runs, newest first').locator;
  const first = failed.getByRole('row').nth(1);
  await expect(first).toContainText(step(newestFailed.failedStep ?? ''), { timeout: 30_000 });
  await expect(first).toContainText(newestFailed.error ?? '');
  await expect(first).toContainText(agent(newestFailed.name));
  await expect(dashboardPage).toHavePanelErrors(0);
  await expectTiles(page, [
    ['Failed runs, last 15 min', true],
    ['Error rate, last 15 min', false],
    ['p95 run time', false],
    ['Runs per minute', false],
  ]);
  await screenshot(page, 'dashboard-oncall');

  await first.getByRole('link', { name: /Open trace/ }).click();
  await expect(page.getByText(newestFailed.name).first()).toBeVisible({ timeout: 30_000 });
});
