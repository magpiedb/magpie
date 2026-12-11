import { expect, test } from '@grafana/plugin-e2e';

import { RANGE, rootName, screenshot, summary } from './env';

test.use({ viewport: { width: 1600, height: 1000 } });

test('search in Explore shows the failed spans as logs', async ({ explorePage, page }) => {
  await explorePage.datasource.set('Magpie');
  await explorePage.timeRange.set(RANGE);
  const row = explorePage.getQueryEditorRow('A');
  await expect(row.getByRole('radio', { name: 'Search' })).toBeChecked();
  // The switch runs the query (a click on "Run query" while it runs would cancel it).
  const answer = explorePage.waitForQueryDataResponse();
  await row.getByRole('switch', { name: /Errors only/ }).click({ force: true });
  await expect(answer).toBeOK();
  await expect(page.getByText('timeout reading the made-up order store').first()).toBeVisible();
  await screenshot(page, 'explore-search');
});

test('trace by id opens the trace view with the tags of each span', async ({ explorePage, page }) => {
  await explorePage.datasource.set('Magpie');
  await explorePage.timeRange.set(RANGE);
  const row = explorePage.getQueryEditorRow('A');
  await row.getByRole('radio', { name: 'Trace', exact: true }).click();
  const traceId = row.getByRole('textbox', { name: 'Trace ID' });
  await traceId.fill(summary.slowestTraceId);
  const answer = explorePage.waitForQueryDataResponse();
  await traceId.press('Enter');
  await expect(answer).toBeOK();
  await expect(page.getByText(rootName(summary.slowestTraceId)).first()).toBeVisible();
  // Open the model call: its tags hold the model, the tokens and the cost.
  await page
    .getByText(/^chat model-/)
    .first()
    .click();
  // The section "Span attributes": its header lists every tag while it is closed, its table while it is open
  // (the same markup in Grafana 12.3 and 13: a <strong> label in the header, in the section).
  const details = page
    .locator('strong', { hasText: /^Span attributes$/ })
    .first()
    .locator('../..');
  await expect(details).toBeVisible();
  const text = await details.innerText();
  expect(text, text).toContain('tokens.input');
  expect(text, text).toContain('cost.usd');
  await screenshot(page, 'trace-view');
});
