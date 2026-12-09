// SPDX-License-Identifier: Apache-2.0

import type { ColumnFilter, Value } from '@/lib/tauri';
import { survivesDouble } from './numericPrecision';

const MAX_LENGTH = 4096;
const MAX_CONDITIONS = 16;
const IDENTIFIER = /^("(?:[^"\r\n]|"")+"|[\p{L}_][\p{L}\p{N}_$]*)\s*/u;
const LITERAL = /^(?:'((?:[^'\r\n]|'')*)'|([+-]?(?:\d+(?:\.\d*)?|\.\d+))\b|\b(TRUE|FALSE)\b)/i;
const OPERATORS = {
  '=': 'eq',
  '!=': 'neq',
  '<>': 'neq',
  '>': 'gt',
  '>=': 'gte',
  '<': 'lt',
  '<=': 'lte',
  LIKE: 'like',
} as const;

export type TableWhereResult =
  | { filters: ColumnFilter[] }
  | { error: 'syntax' | 'column' | 'number' | 'limit' };

/** Parse a WHERE subset into the existing bound-filter API, never into executable SQL. */
export function parseTableWhere(source: string, columns: readonly string[]): TableWhereResult {
  if (source.length > MAX_LENGTH) return { error: 'limit' };
  let rest = source.trim();
  if (!rest) return { filters: [] };
  rest = rest.replace(/^WHERE\s+/i, '');
  const filters: ColumnFilter[] = [];

  do {
    if (filters.length >= MAX_CONDITIONS) return { error: 'limit' };
    const identifier = IDENTIFIER.exec(rest);
    if (!identifier) return { error: 'syntax' };
    const token = identifier[1];
    const quoted = token.startsWith('"');
    const name = quoted ? token.slice(1, -1).replace(/""/g, '"') : token;
    const candidates = columns.filter(column =>
      quoted ? column === name : column.toLowerCase() === name.toLowerCase()
    );
    const column = candidates.includes(name)
      ? name
      : candidates.length === 1
        ? candidates[0]
        : null;
    if (column === null) return { error: 'column' };
    rest = rest.slice(identifier[0].length);

    const nullCheck = /^IS\s+(?:(NOT)\s+)?NULL\b\s*/i.exec(rest);
    if (nullCheck) {
      filters.push({ column, operator: nullCheck[1] ? 'is_not_null' : 'is_null', value: null });
      rest = rest.slice(nullCheck[0].length);
    } else {
      const operator = /^(>=|<=|<>|!=|=|>|<|LIKE\b)\s*/i.exec(rest);
      if (!operator) return { error: 'syntax' };
      rest = rest.slice(operator[0].length);
      const literal = LITERAL.exec(rest);
      if (!literal) return { error: 'syntax' };
      const op = OPERATORS[operator[1].toUpperCase() as keyof typeof OPERATORS];
      const [, string, number, bool] = literal;
      if (op === 'like' && string === undefined) return { error: 'syntax' };
      if (number !== undefined) {
        const parsed = Number(number);
        if (
          !survivesDouble(number) ||
          (Number.isInteger(parsed) && !Number.isSafeInteger(parsed))
        ) {
          return { error: 'number' };
        }
      }
      const value =
        string !== undefined
          ? string.replace(/''/g, "'")
          : number !== undefined
            ? Number(number)
            : bool.toUpperCase() === 'TRUE';
      filters.push({ column, operator: op, value });
      rest = rest.slice(literal[0].length).trimStart();
    }

    if (!rest) return { filters };
    const and = /^AND\b\s*/i.exec(rest);
    if (!and) return { error: 'syntax' };
    rest = rest.slice(and[0].length);
  } while (rest);

  return { error: 'syntax' };
}

export function tableWhereCellCondition(column: string, value: Value): string | null {
  if (!column || /[\r\n]/.test(column)) return null;
  const name = `"${column.replace(/"/g, '""')}"`;
  if (value === null) return `${name} IS NULL`;
  if (typeof value === 'boolean') return `${name} = ${value ? 'TRUE' : 'FALSE'}`;
  if (typeof value === 'number' && Number.isFinite(value)) {
    const number = String(value);
    if (!survivesDouble(number) || (Number.isInteger(value) && !Number.isSafeInteger(value))) {
      return null;
    }
    return `${name} = ${number}`;
  }
  if (typeof value !== 'string' || /[\r\n]/.test(value) || value.length > MAX_LENGTH) return null;
  const expression = `${name} = '${value.replace(/'/g, "''")}'`;
  return expression.length <= MAX_LENGTH ? expression : null;
}
