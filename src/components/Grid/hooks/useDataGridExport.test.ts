// SPDX-License-Identifier: Apache-2.0

import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { QueryResult } from '@/lib/tauri';
import { useDataGridExport } from './useDataGridExport';

const { encode, save, write } = vi.hoisted(() => ({
  encode: vi.fn(),
  save: vi.fn(),
  write: vi.fn(),
}));

vi.mock('react', () => ({ useCallback: (fn: () => unknown) => fn }));
vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock('sonner', () => ({ toast: { error: vi.fn(), success: vi.fn() } }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ save }));
vi.mock('@tauri-apps/plugin-fs', () => ({ writeFile: write }));
vi.mock('@/lib/tauri/fileOutput', () => ({ encodeGridWorkbook: encode }));

function fixture() {
  const result: QueryResult = {
    columns: [
      { name: 'ID', data_type: 'NUMBER', nullable: false },
      { name: 'SECRET', data_type: 'VARCHAR', nullable: true, masked: true },
      { name: 'NOTE', data_type: 'VARCHAR', nullable: true },
    ],
    rows: [],
    execution_time_ms: 0,
  };
  const rows = [
    { original: { ID: '00123456789123456789', SECRET: 'hidden', NOTE: '=1+1' } },
    { original: { ID: '2', SECRET: 'hidden', NOTE: null } },
  ];
  return { result, rows };
}

describe('local grid Excel export', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    save.mockResolvedValue('C:/tmp/sample.xlsx');
    encode.mockResolvedValue(new Uint8Array([80, 75]));
  });

  it('saves selected rows only, excludes masked columns and uses exact text', async () => {
    const { result, rows } = fixture();
    await useDataGridExport({
      rows,
      getSelectedRows: () => [rows[0]],
      result,
      tableName: 'sample',
    }).exportExcel();
    expect(encode).toHaveBeenCalledWith(['ID', 'NOTE'], [['00123456789123456789', '=1+1']]);
    expect(write).toHaveBeenCalledWith('C:/tmp/sample.xlsx', new Uint8Array([80, 75]));
  });

  it('uses loaded rows when nothing is selected and does not write after cancellation', async () => {
    const { result, rows } = fixture();
    const { exportExcel } = useDataGridExport({ rows, getSelectedRows: () => [], result });
    save.mockResolvedValueOnce(null);
    await exportExcel();
    expect(encode).not.toHaveBeenCalled();
    expect(write).not.toHaveBeenCalled();
    await exportExcel();
    expect(encode).toHaveBeenCalledWith(
      ['ID', 'NOTE'],
      [
        ['00123456789123456789', '=1+1'],
        ['2', null],
      ]
    );
  });
});
