import { expect, test } from '@grafana/plugin-e2e';

import { RANGE, summary } from './env';

test.use({ viewport: { width: 1600, height: 1000 } });

test('metrics: cost split by model gives one series per model', async ({ panelEditPage, page }) => {
  await panelEditPage.datasource.set('Magpie');
  await panelEditPage.timeRange.set(RANGE);
  const row = panelEditPage.getQueryEditorRow('A');
  await expect(row.getByRole('radio', { name: 'Metrics' })).toBeChecked();
  await row.getByRole('combobox', { name: 'Metric' }).click();
  await page.getByRole('option', { name: /^Cost \(USD\)/ }).click();
  await row.getByRole('combobox', { name: 'Split by' }).click();
  // The choice runs the query (a click on Refresh while it runs can cancel it): wait for the answer of the split query.
  const answer = page.waitForResponse(
    (r) =>
      /\/api\/ds\/query|\/apis\/query\.grafana\.app\//.test(r.url()) &&
      /"metric":"cost"/.test(r.request().postData() ?? '') &&
      /"splitBy":"model"/.test(r.request().postData() ?? '')
  );
  await page.getByRole('option', { name: 'Model', exact: true }).click();
  const res = await answer;
  expect(res.ok()).toBe(true);
  const body = await res.json();
  const names = body.results.A.frames.map(
    (f: { schema: { fields: Array<{ labels?: Record<string, string> }> } }) => f.schema.fields[1].labels?.model
  );
  expect(names.sort()).toEqual(Object.keys(summary.byModel).sort());
});

test('traces: a table of traces with a link to each trace', async ({ panelEditPage, page }) => {
  await panelEditPage.datasource.set('Magpie');
  await panelEditPage.timeRange.set(RANGE);
  await panelEditPage.setVisualization('Table');
  const row = panelEditPage.getQueryEditorRow('A');
  await row.getByRole('radio', { name: 'Traces' }).click();
  const res = await panelEditPage.refreshPanel();
  expect(res.ok()).toBe(true);
  const frame = (await res.json()).results.A.frames[0];
  const names: string[] = frame.schema.fields.map((f: { name: string }) => f.name);
  expect(names).toEqual(
    expect.arrayContaining(['time', 'traceId', 'name', 'service', 'models', 'duration', 'cost', 'status'])
  );
  expect(frame.data.values[names.indexOf('traceId')]).toHaveLength(summary.traces);
  // The table shows the first columns on screen (the others are to the right).
  await expect(panelEditPage.panel.fieldNames).toContainText(['Time', 'Trace ID', 'Name', 'Service']);
  // The default order is newest first: the last trace sent is the first row.
  const newest = summary.traceIds[summary.traceIds.length - 1];
  await expect(page.getByRole('link', { name: newest })).toBeVisible();
});

test('code mode starts with the JSON body of the builder', async ({ panelEditPage, page }) => {
  await panelEditPage.datasource.set('Magpie');
  const row = panelEditPage.getQueryEditorRow('A');
  await row.getByRole('radio', { name: 'Search' }).click();
  await row.getByRole('switch', { name: /Errors only/ }).click({ force: true });
  await row.getByRole('radio', { name: 'Code' }).click();
  await expect(row.getByText('The body of POST /v1/search')).toBeVisible();
  await expect(row.getByText('"hasError": true')).toBeVisible();
  await expect(panelEditPage.refreshPanel()).toBeOK();
});
