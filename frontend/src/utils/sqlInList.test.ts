import { describe, expect, it } from 'vitest';
import type { DatabaseKind, DataValue } from '../types';
import { quoteString, sqlLiteral, toSqlInList } from './sqlInList';

const T = (v: string): DataValue => ({ type: 'Text', value: v });
const D = (v: string): DataValue => ({ type: 'DateTime', value: v });
const I = (v: number): DataValue => ({ type: 'Int', value: v });
const NULL: DataValue = { type: 'Null' };

describe('quoteString', () => {
  it('doubles single quotes', () => {
    for (const k of ['oracle', 'postgres', 'mysql', 'mssql', 'sqlite'] as DatabaseKind[]) {
      expect(quoteString("it's", k)).toBe("'it''s'");
    }
  });

  it('MySQL never puts a backslash inside a literal', () => {
    expect(quoteString('a\\b\'', 'mysql')).toBe("CONCAT('a', CHAR(92 USING utf8mb4), 'b''')");
    expect(quoteString('a\\b', 'postgres')).toBe("'a\\b'");
  });
});

describe('sqlLiteral', () => {
  it('numbers, NULL, booleans', () => {
    expect(sqlLiteral(I(5), 'oracle')).toBe('5');
    expect(sqlLiteral(NULL, 'oracle')).toBe('NULL');
    expect(sqlLiteral({ type: 'Bool', value: true }, 'oracle')).toBe('1');
    expect(sqlLiteral({ type: 'Bool', value: true }, 'mssql')).toBe('1');
    expect(sqlLiteral({ type: 'Bool', value: false }, 'postgres')).toBe('FALSE');
  });

  it('SQL Server text is N-prefixed', () => {
    expect(sqlLiteral(T("O'Neil"), 'mssql')).toBe("N'O''Neil'");
  });

  it('dates use explicit-format functions per database', () => {
    expect(sqlLiteral(D('2024-05-06'), 'oracle')).toBe("TO_DATE('2024-05-06', 'YYYY-MM-DD')");
    expect(sqlLiteral(D('2024-05-06 07:08:09.123'), 'oracle')).toBe("TO_TIMESTAMP('2024-05-06 07:08:09.123', 'YYYY-MM-DD HH24:MI:SS.FF')");
    expect(sqlLiteral(D('2024-05-06 07:08:09 +09:00'), 'oracle')).toBe("TO_TIMESTAMP_TZ('2024-05-06 07:08:09 +09:00', 'YYYY-MM-DD HH24:MI:SS TZH:TZM')");
    expect(sqlLiteral(D('2024-05-06 07:08:09'), 'postgres')).toBe("CAST('2024-05-06 07:08:09' AS TIMESTAMP)");
    expect(sqlLiteral(D('2024-05-06 07:08:09.5'), 'mysql')).toBe("STR_TO_DATE('2024-05-06 07:08:09.5', '%Y-%m-%d %H:%i:%s.%f')");
    expect(sqlLiteral(D('2024-05-06'), 'mssql')).toBe("CONVERT(DATE, '2024-05-06', 23)");
    expect(sqlLiteral(D('07:08:09'), 'postgres')).toBe("CAST('07:08:09' AS TIME)");
    expect(sqlLiteral(D('2024-05-06'), 'sqlite')).toBe("'2024-05-06'");
  });

  it('bytes are hex per database', () => {
    const b: DataValue = { type: 'Bytes', value: [0xde, 0xad] };
    expect(sqlLiteral(b, 'oracle')).toBe("HEXTORAW('DEAD')");
    expect(sqlLiteral(b, 'mssql')).toBe('0xDEAD');
    expect(sqlLiteral(b, 'postgres')).toBe("DECODE('DEAD', 'hex')");
    expect(sqlLiteral(b, 'mysql')).toBe("X'DEAD'");
  });

  it('JSON is cast only for json/jsonb columns', () => {
    const j: DataValue = { type: 'Json', value: { a: 1 } };
    expect(sqlLiteral(j, 'postgres', 'jsonb')).toBe('CAST(\'{"a":1}\' AS JSONB)');
    expect(sqlLiteral(j, 'postgres', 'text')).toBe('\'{"a":1}\'');
    expect(sqlLiteral(j, 'mysql', 'json')).toBe('CAST(\'{"a":1}\' AS JSON)');
  });
});

describe('toSqlInList', () => {
  it('single column: comma list, duplicates removed', () => {
    expect(toSqlInList([[T('a')], [I(1)], [NULL], [T('a')]], 'postgres')).toBe("'a', 1, NULL");
  });

  it('several columns: one parenthesised tuple per row', () => {
    expect(toSqlInList([[I(1), T('x')], [I(2), T('y')]], 'oracle')).toBe("(1, 'x'), (2, 'y')");
  });

  it('Oracle over 1000 values: full condition split into OR-ed chunks of 1000', () => {
    const many = Array.from({ length: 2001 }, (_, i) => [I(i)]);
    const out = toSqlInList(many, 'oracle', [], ['ID']);
    expect(out.startsWith('("ID" IN (0, 1,')).toBe(true);
    expect(out.split('\n OR ').length).toBe(3);
    expect(out.endsWith('"ID" IN (2000))')).toBe(true);
  });

  it('Oracle up to 1000 values and other databases stay values-only', () => {
    const k = Array.from({ length: 1000 }, (_, i) => [I(i)]);
    expect(toSqlInList(k, 'oracle', [], ['ID']).startsWith('0, 1, 2')).toBe(true);
    const many = Array.from({ length: 1500 }, (_, i) => [I(i)]);
    expect(toSqlInList(many, 'postgres', [], ['id']).startsWith('0, 1')).toBe(true);
  });

  it('Oracle multi-column tuples over 1000', () => {
    const many = Array.from({ length: 1001 }, (_, i) => [I(i), T('x')]);
    const out = toSqlInList(many, 'oracle', [], ['A', 'B']);
    expect(out.startsWith(`(("A", "B") IN ((0, 'x'),`)).toBe(true);
  });

  it('compares a PostgreSQL REAL column in single precision', () => {
    const f = { type: 'Float' as const, value: 0.1 };
    expect(toSqlInList([[f]], 'postgres', ['FLOAT4'])).toBe('CAST(0.1 AS REAL)');
    expect(toSqlInList([[f]], 'postgres', ['FLOAT8'])).toBe('0.1');
    expect(toSqlInList([[f]], 'mssql', ['FLOAT4'])).toBe('0.1');
  });
});

describe('doubles that do not fit a decimal', () => {
  const F = (value: number, exact?: string): DataValue => ({ type: 'Float', value, ...(exact === undefined ? {} : { exact }) });
  const kinds: DatabaseKind[] = ['mysql', 'mssql', 'oracle', 'postgres', 'sqlite'];

  it('stay plain decimals while the database reads them exactly', () => {
    for (const k of kinds) {
      expect([0.1, -12345.678, 1e-7, 1e21].map((v) => sqlLiteral(F(v), k))).toEqual(['0.1', '-12345.678', '0.0000001', '1000000000000000000000']);
      expect(sqlLiteral(F(Number('12345678901234567890123456789.12'), '12345678901234567890123456789.12'), k)).toBe('12345678901234567890123456789.12');
    }
  });

  it('are written with an exponent where a decimal would be changed or refused', () => {
    const lits = (v: number, type = '') => kinds.map((k) => sqlLiteral(F(v), k, type));
    expect(lits(1e300)).toEqual(['1e300', '1e300', '1e300d', '1e300', '1e300']);
    expect(lits(-1.5e-300)).toEqual(['-1.5e-300', '-1.5e-300', '-1.5e-300d', '-1.5e-300', '-1.5e-300']);
    expect(lits(5e-324)).toEqual(['5e-324', '(6.26302612502804e-294 * 7.888609052210118e-31)', '5e-324d', '5e-324', '5e-324']);
    expect(lits(-0)).toEqual(['-0e0', '-0e0', '0', "CAST('-0' AS DOUBLE PRECISION)", '0']);
    // 각 DB 의 경계 (서버의 literal.rs 테스트와 같은 값)
    const plain = (v: number, k: DatabaseKind) => !/e/.test(sqlLiteral(F(v), k));
    expect([1e64, 1e-30, 1e65, 1e-31].map((v) => plain(v, 'mysql'))).toEqual([true, true, false, false]);
    expect([1e37, 1e-38, 1e38, 1e-39].map((v) => plain(v, 'mssql'))).toEqual([true, true, false, false]);
    expect([9.9e125, 1e-130, 1e126, 1e-131].map((v) => plain(v, 'oracle'))).toEqual([true, true, false, false]);
  });

  it('MySQL FLOAT: conditions use the value MySQL compares, new values keep the short form', () => {
    expect(sqlLiteral(F(0.1), 'mysql', 'FLOAT')).toBe('0.1');
    expect(sqlLiteral(F(0.1), 'mysql', 'FLOAT', 'key')).toBe('0.10000000149011612');
    expect(toSqlInList([[F(1.2345678)], [F(0.5)]], 'mysql', ['FLOAT'])).toBe('1.2345677614212036, 0.5');
    // 짧은 표기는 범위를 넘는다고 거부한다
    expect(sqlLiteral(F(3.4028235e38), 'mysql', 'FLOAT')).toBe('340282346638528860000000000000000000000');
    expect(sqlLiteral(F(0.1), 'mysql', 'DOUBLE', 'key')).toBe('0.1');
  });

  it('SQL Server REAL: an exponent literal is compared as REAL', () => {
    expect(toSqlInList([[F(0.1)], [F(1e-40)]], 'mssql', ['FLOAT4'])).toBe('0.1, CAST(1e-40 AS REAL)');
  });

  it('Oracle NaN and infinity follow the column type', () => {
    expect(sqlLiteral(T('NaN'), 'oracle', 'BINARY_DOUBLE')).toBe('BINARY_DOUBLE_NAN');
    expect(sqlLiteral(T('-Infinity'), 'oracle', 'BINARY_FLOAT')).toBe('-BINARY_FLOAT_INFINITY');
    expect(sqlLiteral(T('NaN'), 'oracle', 'VARCHAR2(10)')).toBe("'NaN'");
    expect(sqlLiteral(T('NaN'), 'postgres', 'FLOAT8')).toBe("'NaN'");
  });
});

describe('SQLite infinity', () => {
  it('is written as a number that overflows, and the word in a text column stays text', () => {
    const inf = (value: string): DataValue => ({ type: 'Float', value });
    expect(toSqlInList([[inf('Infinity')], [inf('-Infinity')]], 'sqlite', ['REAL'])).toBe('9e999, -9e999');
    expect(sqlLiteral(T('Infinity'), 'sqlite', 'TEXT')).toBe("'Infinity'");
  });
});
