import { expect, test } from '@grafana/plugin-e2e';

test('an alert rule on a metrics query evaluates', async ({ alertRuleEditPage, page }) => {
  // Keep the body of the preview request: a failure shows what the rule editor sent.
  const sent: string[] = [];
  page.on('request', (r) => {
    if (r.method() === 'POST' && /\/eval\b/.test(r.url())) {
      sent.push(`${r.url()} ${r.postData() ?? ''}`);
    }
  });
  const query = await alertRuleEditPage.getQueryRow();
  await query.datasource.set('Magpie');
  // The default query of an alert rule: metrics, failed spans.
  await expect(query.locator.getByRole('radio', { name: 'Metrics' })).toBeChecked();
  const res = await alertRuleEditPage.evaluate();
  expect(res.ok(), `${await res.text()}\nsent: ${sent.join('\n')}`).toBe(true);
});
