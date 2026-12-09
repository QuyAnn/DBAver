// SPDX-License-Identifier: Apache-2.0

import type { Row } from '@tanstack/react-table';
import { save } from '@tauri-apps/plugin-dialog';
import { writeFile, writeTextFile } from '@tauri-apps/plugin-fs';
import { useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import { toast } from 'sonner';
import { exactIntReplacer } from '@/lib/query/exactInt';
import type { QueryResult } from '@/lib/tauri';
import { encodeGridWorkbook } from '@/lib/tauri/fileOutput';
import { escapeCSV, formatValue, type RowData } from '../utils/dataGridUtils';

type ExportRow = Pick<Row<RowData>, 'original'>;

interface UseDataGridExportProps {
  rows: ExportRow[];
  getSelectedRows: () => ExportRow[];
  result: QueryResult | null;
  tableName?: string;
}

export function useDataGridExport({
  rows,
  getSelectedRows,
  result,
  tableName,
}: UseDataGridExportProps) {
  const { t } = useTranslation();

  const exportToFile = useCallback(
    async (format: 'csv' | 'json') => {
      const selectedRows = getSelectedRows();
      const rowsToExport = selectedRows.length > 0 ? selectedRows : rows;

      if (rowsToExport.length === 0) {
        toast.error(t('grid.noDataToExport'));
        return;
      }

      const columnNames = result?.columns.map(c => c.name) || [];
      let content = '';
      let extension = '';
      const defaultName = tableName || 'export';

      if (format === 'csv') {
        extension = 'csv';
        const header = columnNames.join(',');
        const dataRows = rowsToExport.map(row =>
          columnNames
            .map(col => {
              const value = row.original[col];
              const formatted = formatValue(value);
              return escapeCSV(formatted);
            })
            .join(',')
        );
        content = [header, ...dataRows].join('\n');
      } else {
        extension = 'json';
        const jsonData = rowsToExport.map(row => row.original);
        content = JSON.stringify(jsonData, exactIntReplacer, 2);
      }

      try {
        const filePath = await save({
          defaultPath: `${defaultName}.${extension}`,
          filters: [
            {
              name: format.toUpperCase(),
              extensions: [extension],
            },
          ],
        });

        if (filePath) {
          await writeTextFile(filePath, content);
          toast.success(
            t('grid.exportSuccess', {
              count: rowsToExport.length,
              path: filePath.split(/[\\/]/).pop(),
            })
          );
        }
      } catch (err) {
        console.error('Export failed:', err);
        toast.error(t('grid.exportError'), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [rows, getSelectedRows, result, tableName, t]
  );

  const exportExcel = useCallback(async () => {
    const selectedRows = getSelectedRows();
    const rowsToExport = selectedRows.length > 0 ? selectedRows : rows;
    const columns = result?.columns.filter(column => !column.masked) ?? [];

    if (rowsToExport.length === 0 || columns.length === 0) {
      toast.error(t('grid.noDataToExport'));
      return;
    }

    try {
      const filePath = await save({
        defaultPath: `${tableName || 'export'}.xlsx`,
        filters: [{ name: t('export.format.xlsx'), extensions: ['xlsx'] }],
      });
      if (!filePath) return;

      // Avoid building an excessively large IPC payload. The encoder also validates its input.
      if ((rowsToExport.length + 1) * columns.length > 100_000) {
        toast.error(t('grid.excelExportTooLarge'));
        return;
      }
      let units = columns.reduce((sum, column) => sum + column.name.length, 0);
      const values: (string | null)[][] = [];
      for (const row of rowsToExport) {
        const cells = columns.map(column => {
          const value = row.original[column.name];
          return value == null ? null : formatValue(value);
        });
        units += cells.reduce((sum, cell) => sum + (cell?.length ?? 0), 0);
        if (units > 4 * 1024 * 1024) {
          toast.error(t('grid.excelExportTooLarge'));
          return;
        }
        values.push(cells);
      }
      const bytes = await encodeGridWorkbook(
        columns.map(column => column.name),
        values
      );
      await writeFile(filePath, bytes);
      toast.success(
        t('grid.exportSuccess', {
          count: rowsToExport.length,
          path: filePath.split(/[\\/]/).pop(),
        })
      );
    } catch (err) {
      toast.error(t('grid.exportError'), {
        description: err instanceof Error ? err.message : String(err),
      });
    }
  }, [rows, getSelectedRows, result, tableName, t]);

  return { exportToFile, exportExcel };
}
