import { describe, expect, it } from 'vitest';
import type { ColumnMeta, DataValue, DatabaseKind } from '../../types';
import { parseEdited } from '../../utils/dataValue';
import { editBase, nullHint, typeHint } from './model';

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
