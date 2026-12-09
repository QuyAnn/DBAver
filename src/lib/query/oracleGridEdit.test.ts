// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from 'vitest';
import type { TableSchema } from '@/lib/tauri';
import { editableOracleGridColumns, parseOracleGridValue } from './oracleGridEdit';

const schema: TableSchema = {
  columns: [
    { name: 'ID', data_type: 'NUMBER', nullable: false, is_primary_key: true },
    { name: 'LABEL', data_type: 'VARCHAR2', nullable: true, is_primary_key: false },
    { name: 'CREATED_AT', data_type: 'TIMESTAMP(6)', nullable: true, is_primary_key: false },
    { name: 'AMOUNT', data_type: 'NUMBER', nullable: true, is_primary_key: false },
  ],
  primary_key: ['ID'],
  foreign_keys: [],
  indexes: [],
};

describe('Oracle grid edit', () => {
  it('limits editing to supported columns on tables with an unmasked usable key', () => {
    const noMask = new Set<string>();
    expect(editableOracleGridColumns(schema, noMask)).toEqual(new Set(['LABEL', 'AMOUNT']));
    expect(editableOracleGridColumns(schema, new Set(['LABEL']))).toEqual(new Set(['AMOUNT']));
    expect(editableOracleGridColumns(schema, new Set(['ID'])).size).toBe(0);
    expect(editableOracleGridColumns({ ...schema, primary_key: [] }, noMask).size).toBe(0);
    expect(editableOracleGridColumns({ ...schema, primary_key: ['CREATED_AT'] }, noMask).size).toBe(
      0
    );
  });

  it('retains exact numeric text, spacing and lowercase null; treats NULL or empty as null', () => {
    expect(parseOracleGridValue('12345678901234567890.0123456789')).toBe(
      '12345678901234567890.0123456789'
    );
    expect(parseOracleGridValue('  hello  ')).toBe('  hello  ');
    expect(parseOracleGridValue('null')).toBe('null');
    expect(parseOracleGridValue('')).toBeNull();
    expect(parseOracleGridValue(' NULL ')).toBeNull();
  });
});
