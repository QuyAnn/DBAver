// SPDX-License-Identifier: Apache-2.0

import type { TableSchema, Value } from '@/lib/tauri';

const editableTypes = new Set(['CHAR', 'VARCHAR2', 'NUMBER', 'FLOAT']);

export function editableOracleGridColumns(
  schema: TableSchema | null | undefined,
  maskedColumns: Set<string>
): Set<string> {
  const keys = schema?.primary_key;
  if (!schema || !keys?.length) return new Set();

  const editable = new Set(
    schema.columns
      .filter(column => editableTypes.has(column.data_type) && !maskedColumns.has(column.name))
      .map(column => column.name)
  );
  if (!keys.every(key => editable.has(key))) return new Set();
  for (const key of keys) editable.delete(key);
  return editable;
}

export function parseOracleGridValue(raw: string): Value {
  // Oracle NUMBER may have more precision than a JavaScript number. Keep the
  // exact input text until the Rust driver binds it as a typed Oracle value.
  return raw.trim() === 'NULL' || raw === '' ? null : raw;
}
