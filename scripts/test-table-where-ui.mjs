// SPDX-License-Identifier: Apache-2.0

import assert from 'node:assert/strict';
const { chromium } = await import(process.env.QOREDB_PLAYWRIGHT_MODULE ?? 'playwright');
const browser = await chromium.launch({
  headless: true,
  executablePath: process.env.QOREDB_CHROMIUM_EXECUTABLE,
});
const page = await browser.newPage({ viewport: { width: 1100, height: 700 } });
const errors = [];
page.setDefaultTimeout(8000);
page.on('pageerror', error => errors.push(error.message));
const providers = {
  TabProvider:
    'export const useTabActions = () => ({openTab(){}}); export const useTabContext = useTabActions; export const useTabState = () => ({activeTabId:"fixture"});',
  SessionProvider: 'export const useSessionContext = () => ({savedConnections:[]});',
  WorkspaceProvider: 'export const useWorkspace = () => ({projectId:"fixture",activeWorkspace:null});',
  LicenseProvider: 'export const useLicense = () => ({isFeatureEnabled:()=>false});',
  AiPreferencesProvider: 'export const useAiPreferences = () => ({isReady:false});',
  PluginProvider: 'export const usePlugins = () => ({contributions:{resultViewers:[],cellActions:[],cellRenderers:[]}});',
};
for (const [name, body] of Object.entries(providers)) {
  await page.route(`**/src/providers/${name}.tsx*`, route =>
    route.fulfill({ contentType: 'application/javascript', body })
  );
}
await page.addInitScript(() => {
  window.$RefreshReg$ = () => {};
  window.$RefreshSig$ = () => type => type;
  window.__calls = [];
  const columns = [
    { name: 'ID', data_type: 'integer', nullable: false },
    { name: 'NAME', data_type: 'text', nullable: false },
    { name: 'BALANCE', data_type: 'integer', nullable: false },
  ];
  const rows = [
    { values: [1, "O'Brien", 700] },
    { values: [2, 'River', 100] },
    { values: [3, 'Field', 350] },
  ];
  window.__TAURI_INTERNALS__ = {
    transformCallback: () => 1,
    invoke: async (command, args) => {
      if (command.startsWith('plugin:event|')) return 1;
      if (command === 'describe_table') {
        return { success: true, schema: { columns, primary_key: ['ID'], foreign_keys: [], indexes: [] } };
      }
      if (command === 'query_table') {
        const { filters, search, page, page_size } = args.options;
        window.__calls.push({ table: args.table, search, filters, page });
        let selected = rows;
        for (const filter of filters ?? []) {
          const index = columns.findIndex(column => column.name === filter.column);
          selected = selected.filter(row =>
            filter.operator === 'gt' ? row.values[index] > filter.value : row.values[index] === filter.value
          );
        }
        if (search) selected = selected.filter(row => row.values[1].toLowerCase().includes(search.toLowerCase()));
        return {
          success: true,
          result: {
            result: { columns, rows: selected, execution_time_ms: 1 },
            page,
            page_size,
            has_more: false,
            pagination_strategy: 'offset',
            ordering_guarantee: 'none',
          },
        };
      }
      throw new Error('Unexpected fixture IPC: ' + command);
    },
  };
});
try {
  await page.goto(new URL('/scripts/fixtures/table-where/index.html?lang=en', process.env.QOREDB_UI_BASE_URL ?? 'http://127.0.0.1:1430').href);
  const dataCell = value => page.locator('td').filter({ has: page.getByText(value, { exact: true }) });
  const visible = locator => locator.waitFor({ state: 'visible' });
  const gone = locator => locator.waitFor({ state: 'hidden' });
  const where = page.getByLabel('WHERE', { exact: true });
  await visible(dataCell("O'Brien"));
  await where.fill('BALANCE > 250');
  await where.press('Enter');
  await gone(dataCell('River'));
  await visible(dataCell('Field'));
  await where.fill('BALANCE > 250 OR ID = 2');
  await where.press('Enter');
  await visible(page.getByRole('alert'));
  assert.equal(await page.evaluate(() => window.__calls.at(-1).filters[0].value), 250);
  await where.fill('BALANCE > 250');
  await dataCell("O'Brien").locator('button').click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Filter by this value' }).click();
  await gone(dataCell('Field'));
  await visible(dataCell("O'Brien"));
  assert.deepEqual(await page.evaluate(() => window.__calls.at(-1).filters), [
    { column: 'BALANCE', operator: 'gt', value: 250 },
    { column: 'NAME', operator: 'eq', value: "O'Brien" },
  ]);
  await page.getByRole('button', { name: 'Clear WHERE filter' }).click();
  await visible(dataCell('River'));
  await page.getByRole('textbox', { name: 'Search table data…' }).fill('FIELD');
  await gone(dataCell('River'));
  await visible(dataCell('Field'));
  assert.equal(await page.evaluate(() => window.__calls.at(-1).search), 'FIELD');
  await page.getByRole('button', { name: 'Clear search' }).click();
  await visible(dataCell('River'));
  await where.fill('BALANCE > 250');
  await where.press('Enter');
  await gone(dataCell('River'));
  await page.getByRole('button', { name: 'Switch table' }).click();
  await visible(dataCell('River'));
  assert.equal(await where.inputValue(), '');
  const unexpected = errors.filter(error => !error.includes('ResizeObserver'));
  assert.deepEqual(unexpected, []);
  console.log('Table WHERE, context filter, quick search, and table reset passed');
} catch (error) {
  console.error('Fixture page errors:', errors);
  console.error(await page.locator('body').innerText(), await page.evaluate(() => window.__calls));
  throw error;
} finally {
  await browser.close();
}
