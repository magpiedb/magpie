import { expect, test } from '@grafana/plugin-e2e';

import { magpieUrl, PLUGIN_TYPE, readKey, summary } from './env';

test('"Save & test" connects with a read key and counts the traces', async ({ createDataSourceConfigPage, page }) => {
  const configPage = await createDataSourceConfigPage({ type: PLUGIN_TYPE });
  await page.getByRole('textbox', { name: 'URL' }).fill(magpieUrl);
  await page.getByLabel('API key', { exact: true }).fill(readKey);
  await expect(configPage.saveAndTest()).toBeOK();
  await expect(configPage).toHaveAlert('success', { hasText: `${summary.traces} traces, ${summary.spans} spans` });
});

test('"Save & test" says that the key is refused', async ({ createDataSourceConfigPage, page }) => {
  const configPage = await createDataSourceConfigPage({ type: PLUGIN_TYPE });
  await page.getByRole('textbox', { name: 'URL' }).fill(magpieUrl);
  await page.getByLabel('API key', { exact: true }).fill('mgp_not_a_key_of_this_server');
  await expect(configPage.saveAndTest()).not.toBeOK();
  await expect(configPage).toHaveAlert('error', { hasText: 'refused the API key (401)' });
});

test('"Save & test" says what is wrong with an address that answers nothing', async ({
  createDataSourceConfigPage,
  page,
}) => {
  const configPage = await createDataSourceConfigPage({ type: PLUGIN_TYPE });
  await page.getByRole('textbox', { name: 'URL' }).fill('http://127.0.0.1:1');
  await expect(configPage.saveAndTest()).not.toBeOK();
  await expect(configPage).toHaveAlert('error', { hasText: 'Nothing listens there' });
});
