import { expect, test } from '@grafana/plugin-e2e';

import { summary } from './env';

test('a query variable lists the models', async ({ variableEditPage }) => {
  await variableEditPage.setVariableType('Query');
  await variableEditPage.datasource.set('Magpie');
  await variableEditPage.runQuery();
  await expect(variableEditPage).toDisplayPreviews(Object.keys(summary.byModel).sort());
});
