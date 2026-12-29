import { describe, expect, it } from 'vitest';
import type { ColumnMeta, DataValue, DatabaseKind } from '../../types';
import { parseEdited } from '../../utils/dataValue';
import { compareCells, editBase, matchesFilter, nullHint, typeHint, typedCell } from './model';

const col = (data_type: ColumnMeta['data_type'], raw_type_name = ''): ColumnMeta => ({ name: 'c', data_type, raw_type_name, is_nullable: true, is_primary_key: false });
const intoNull = (input: string, c: ColumnMeta, kind: DatabaseKind = 'postgres') => parseEdited(input, nullHint(c, kind));
const text = (value: string): DataValue => ({ type: 'Text', value });

describe('typing into a NULL cell follows the column type', () => {
  it('keeps exactly what was typed in a text column', () => {
    for (const s of ['007', '1.50', '1e5', '+5', 'true', ' 7 ', '9007199254740993']) {
      expect(intoNull(s, col('Text', 'VARCHAR'))).toEqual(text(s));
      expect(intoNull(s, col('Uuid', 'GUID'), 'mssql')).toEqual(text(s));
      expect(intoNull(s, col('Text', 'VARCHAR(20)'), 'sqlite')).toEqual(text(s));
      // 새 행도 같다
      expect(parseEdited(s, typeHint('Text'))).toEqual(text(s));
    }
    expect(intoNull('  ', col('Text'))).toEqual({ type: 'Null' });
  });

  it('still makes numbers in numeric columns', () => {
    expect(intoNull('007', col('Integer', 'INT4'))).toEqual({ type: 'Int', value: 7 });
    expect(intoNull('+5', col('Integer', 'INT4'))).toEqual({ type: 'Int', value: 5 });
    expect(intoNull('1.50', col('Float', 'NUMERIC'))).toEqual({ type: 'Float', value: 1.5 });
    expect(intoNull('9007199254740993', col('Integer', 'INT8'))).toMatchObject({ type: 'Int', exact: '9007199254740993' });
    expect(intoNull('abc', col('Integer', 'INT4'))).toEqual(text('abc'));
  });

  it('uses the other column types too', () => {
    expect(intoNull('true', col('Boolean', 'BOOL'))).toEqual({ type: 'Bool', value: true });
    expect(intoNull('{"a":1}', col('Json', 'JSONB'))).toEqual({ type: 'Json', value: { a: 1 } });
    expect(intoNull('2024-05-06', col('Date', 'DATE'))).toEqual({ type: 'DateTime', value: '2024-05-06' });
  });

  it('reads the declared type on SQLite, where every column reports Text', () => {
    for (const t of ['INTEGER', 'REAL', 'NUMERIC', 'DECIMAL(10, 2)', 'BOOLEAN', 'POINT', 'CHARINT']) {
      expect(intoNull('007', col('Text', t), 'sqlite')).toEqual({ type: 'Int', value: 7 });
    }
  });

  it('keeps the old guess when the column type is unknown', () => {
    for (const [c, kind] of [[col('Text', ''), 'sqlite'], [col('Text', 'BLOB'), 'sqlite'], [col('Text', 'SSVARIANT'), 'mssql'], [col({ Unknown: 'x' }), 'postgres']] as const) {
      expect(intoNull('007', c, kind)).toEqual({ type: 'Int', value: 7 });
      expect(intoNull('abc', c, kind)).toEqual(text('abc'));
    }
  });
});

describe('typing over NaN or infinity', () => {
  it('makes a number in a float column and leaves text columns alone', () => {
    for (const s of ['NaN', 'Infinity', '-Infinity']) {
      expect(parseEdited('1.5', editBase(text(s), col('Float', 'BINARY_DOUBLE'), 'oracle'))).toEqual({ type: 'Float', value: 1.5 });
      expect(parseEdited('1.5', editBase(text(s), col('Text', 'VARCHAR2'), 'oracle'))).toEqual(text('1.5'));
    }
    expect(editBase({ type: 'Null' }, col('Float', 'FLOAT8'), 'postgres')).toEqual({ type: 'Float', value: 0 });
  });
});

describe('SQLite infinity', () => {
  const typed = (input: string, declared: string, original: DataValue = { type: 'Null' }) => {
    const c = col('Text', declared);
    return typedCell(input, editBase(original, c, 'sqlite'), c, 'sqlite');
  };
  const inf: DataValue = { type: 'Float', value: 'Infinity' };

  it('is a number in columns declared as numbers', () => {
    for (const declared of ['REAL', 'DOUBLE PRECISION', 'FLOAT', 'INTEGER', 'bigint', 'NUMERIC', 'DECIMAL(10,2)']) {
      for (const original of [{ type: 'Null' }, { type: 'Float', value: 1.5 }, { type: 'Int', value: 1 }] as DataValue[]) {
        expect(typed(' Infinity ', declared, original)).toEqual(inf);
        expect(typed('-Infinity', declared, original)).toEqual({ type: 'Float', value: '-Infinity' });
      }
      const c = col('Text', declared);
      expect(typedCell('Infinity', typeHint(c.data_type), c, 'sqlite')).toEqual(inf); // 새 행
    }
  });

  it('stays the typed word in text columns and in other databases', () => {
    for (const declared of ['TEXT', 'VARCHAR(20)', 'CLOB', 'NUMERIC_TEXT', '', 'DATE']) expect(typed('Infinity', declared)).toEqual(text('Infinity'));
    expect(typed('NaN', 'REAL')).toEqual(text('NaN'));
    for (const kind of ['oracle', 'postgres'] as DatabaseKind[]) expect(typedCell('Infinity', { type: 'Float', value: 0 }, col('Float', 'FLOAT8'), kind)).toEqual(text('Infinity'));
  });

  it('is replaced by a typed number, and is not NULL in filters and sorting', () => {
    expect(typed('1.5', 'REAL', inf)).toEqual({ type: 'Float', value: 1.5 });
    expect(matchesFilter(inf, { op: 'isNull', value: '' })).toBe(false);
    expect(matchesFilter(inf, { op: 'equals', value: 'Infinity' })).toBe(true);
    expect(compareCells(inf, { type: 'Float', value: 5 }, 'asc')).toBeGreaterThan(0);
  });
});
