// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from 'vitest';
import { parseTableWhere, tableWhereCellCondition } from './tableWhere';

const columns = ['STATUS', 'BALANCE', 'Store name', 'ACTIVE', 'A"B'];

describe('table WHERE filter', () => {
  it('converts comparisons, literals and AND into bound filters', () => {
    expect(
      parseTableWhere(
        "WHERE status = 'FISH AND CHIPS' AND balance >= 50000000 AND active = true",
        columns
      )
    ).toEqual({
      filters: [
        { column: 'STATUS', operator: 'eq', value: 'FISH AND CHIPS' },
        { column: 'BALANCE', operator: 'gte', value: 50000000 },
        { column: 'ACTIVE', operator: 'eq', value: true },
      ],
    });
  });

  it('preserves a LIKE pattern, supports null and multiple conditions on one column', () => {
    expect(
      parseTableWhere(
        `"Store name" LIKE 'A%' AND balance > -.5 AND balance <= 4.25 AND "A""B" IS NOT NULL`,
        columns
      )
    ).toEqual({
      filters: [
        { column: 'Store name', operator: 'like', value: 'A%' },
        { column: 'BALANCE', operator: 'gt', value: -0.5 },
        { column: 'BALANCE', operator: 'lte', value: 4.25 },
        { column: 'A"B', operator: 'is_not_null', value: null },
      ],
    });
  });

  it.each([
    "status = 'x' OR status = 'y'",
    "status = 'x'; DELETE FROM t",
    "status = 'x' -- note",
    'status = (SELECT name FROM t)',
    'status = null',
    'status LIKE 123',
    'status IS NULL AND',
    'status = no_quotes',
  ])('rejects unsupported expressions: %s', expression => {
    expect(parseTableWhere(expression, columns)).toEqual({ error: 'syntax' });
  });

  it('rejects missing and ambiguous columns, and permits exact quoted case', () => {
    expect(parseTableWhere('secret = 1', columns)).toEqual({ error: 'column' });
    expect(parseTableWhere('NAME = 1', ['Name', 'name'])).toEqual({ error: 'column' });
    expect(parseTableWhere('"Name" = 1', ['Name', 'name'])).toEqual({
      filters: [{ column: 'Name', operator: 'eq', value: 1 }],
    });
  });

  it('does not round large integers or high-precision decimals', () => {
    expect(parseTableWhere('balance = 9007199254740993', columns)).toEqual({ error: 'number' });
    expect(parseTableWhere('balance = 0.1234567890123456789', columns)).toEqual({
      error: 'number',
    });
    expect(parseTableWhere(Array(17).fill('balance = 1').join(' AND '), columns)).toEqual({
      error: 'limit',
    });
    expect(parseTableWhere(' '.repeat(4097), columns)).toEqual({ error: 'limit' });
  });

  it('round-trips exact cell values, including blank text, quotes and null', () => {
    for (const value of [null, '', "O'Brien; -- %", 12.5, false]) {
      const source = tableWhereCellCondition('A"B', value);
      expect(source).not.toBeNull();
      expect(parseTableWhere(source ?? '', columns)).toEqual({
        filters: [{ column: 'A"B', operator: value === null ? 'is_null' : 'eq', value }],
      });
    }
    expect(tableWhereCellCondition('STATUS', 'x\ny')).toBeNull();
    expect(tableWhereCellCondition('STATUS', { json: true })).toBeNull();
  });

  it('clears an empty expression', () => {
    expect(parseTableWhere('  ', columns)).toEqual({ filters: [] });
  });
});
