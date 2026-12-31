import { describe, expect, it } from 'vitest';
import type { MultiDbResult, MultiDbRun } from '../types';
import { textOf } from './dataValue';
import { mergeMultiRun } from './multiMerge';

/** 값은 'DB 이름.컬럼 위치' 로 채워 어느 칸에서 왔는지 알 수 있게 한다 */
const db = (name: string, cols: string[], rowCount = 1): MultiDbResult => ({
  connectionId: name,
  connectionName: name,
  color: '#000',
  success: true,
  error: null,
  data: {
    columns: cols.map((c) => ({ name: c, data_type: 'Text', raw_type_name: `${name}_TEXT`, is_nullable: true, is_primary_key: false })),
    rows: Array.from({ length: rowCount }, () => ({ values: cols.map((_c, i) => ({ type: 'Text', value: `${name}.${i}` })) })),
    total_rows: rowCount,
    affected_rows: 0,
    execution_time_ms: 1,
  },
});
const failed = (name: string, cols?: string[]): MultiDbResult => ({
  ...db(name, cols ?? []),
  success: false,
  data: cols ? db(name, cols).data : null,
  error: 'ORA-00942',
});

const merge = (...results: MultiDbResult[]) => {
  const run: MultiDbRun = { sql: 'select', time: '', results };
  const merged = mergeMultiRun(run, 'CONNECTION')!;
  return {
    merged,
    names: merged.columns.map((c) => c.name),
    // NULL 은 '-' 로 적는다
    rows: merged.rows.map((r) => r.values.map((v) => (v.type === 'Null' ? '-' : textOf(v)))),
  };
};

describe('mergeMultiRun column names', () => {
  it('treats id and ID as one column and keeps the first DB name and metadata', () => {
    const { merged, names, rows } = merge(db('PG', ['id', 'name']), db('ORA', ['ID', 'NAME']));
    expect(names).toEqual(['CONNECTION', 'id', 'name']);
    expect(merged.columns.slice(1).map((c) => c.raw_type_name)).toEqual(['PG_TEXT', 'PG_TEXT']);
    expect(rows).toEqual([['PG', 'PG.0', 'PG.1'], ['ORA', 'ORA.0', 'ORA.1']]);
    expect(merge(db('ORA', ['ID', 'NAME']), db('PG', ['id', 'name'])).names).toEqual(['CONNECTION', 'ID', 'NAME']);
  });

  it('matches exact names only for a name that one result has in several cases', () => {
    const pg = db('PG', ['id', 'ID', 'name']);
    const ora = db('ORA', ['ID', 'NAME']);
    const a = merge(pg, ora);
    expect(a.names).toEqual(['CONNECTION', 'id', 'ID', 'name']);
    expect(a.rows).toEqual([['PG', 'PG.0', 'PG.1', 'PG.2'], ['ORA', '-', 'ORA.0', 'ORA.1']]);
    const b = merge(ora, pg);
    expect(b.names).toEqual(['CONNECTION', 'ID', 'NAME', 'id']);
    expect(b.rows).toEqual([['ORA', 'ORA.0', 'ORA.1', '-'], ['PG', 'PG.1', 'PG.2', 'PG.0']]);
  });

  it('applies a case-sensitive name to every DB, also between DBs that do not have both', () => {
    const { names, rows } = merge(db('A', ['id']), db('B', ['ID']), db('C', ['Id']), db('D', ['ID', 'id']));
    expect(names).toEqual(['CONNECTION', 'id', 'ID', 'Id']);
    expect(rows).toEqual([['A', 'A.0', '-', '-'], ['B', '-', 'B.0', '-'], ['C', '-', '-', 'C.0'], ['D', 'D.1', 'D.0', '-']]);
  });

  it('keeps exact duplicates in order and does not take them for case-sensitive names', () => {
    const { names, rows } = merge(db('PG', ['id', 'v', 'id']), db('ORA', ['ID', 'ID', 'V', 'ID']));
    expect(names).toEqual(['CONNECTION', 'id', 'v', 'id', 'ID']);
    expect(rows).toEqual([['PG', 'PG.0', 'PG.1', 'PG.2', '-'], ['ORA', 'ORA.0', 'ORA.2', 'ORA.1', 'ORA.3']]);
  });

  it('counts duplicates per exact name when the name is case-sensitive', () => {
    const { names, rows } = merge(db('A', ['id', 'ID', 'id']), db('B', ['ID', 'id', 'ID']));
    expect(names).toEqual(['CONNECTION', 'id', 'ID', 'id', 'ID']);
    expect(rows).toEqual([['A', 'A.0', 'A.1', 'A.2', '-'], ['B', 'B.1', 'B.0', '-', 'B.2']]);
  });

  it('pairs a name repeated in one spelling with id and ID of the other DBs in order', () => {
    // SELECT id, amt AS "ID": Oracle 은 두 컬럼이 모두 ID 다
    const pg = db('PG', ['id', 'ID']);
    const lite = db('LITE', ['id', 'ID']);
    const ora = db('ORA', ['ID', 'ID']);
    const a = merge(pg, ora, lite);
    expect(a.names).toEqual(['CONNECTION', 'id', 'ID']);
    expect(a.rows).toEqual([['PG', 'PG.0', 'PG.1'], ['ORA', 'ORA.0', 'ORA.1'], ['LITE', 'LITE.0', 'LITE.1']]);
    // Oracle 이 먼저여도 두 컬럼의 이름이 구분된다
    const b = merge(ora, pg);
    expect(b.names).toEqual(['CONNECTION', 'id', 'ID']);
    expect(b.merged.columns[1].raw_type_name).toBe('ORA_TEXT');
    expect(b.rows).toEqual([['ORA', 'ORA.0', 'ORA.1'], ['PG', 'PG.0', 'PG.1']]);
    const c = merge(db('PG', ['ID', 'v', 'id', 'id']), db('ORA', ['ID', 'V', 'ID', 'ID']));
    expect(c.names).toEqual(['CONNECTION', 'ID', 'v', 'id', 'id']);
    expect(c.rows[1]).toEqual(['ORA', 'ORA.0', 'ORA.1', 'ORA.2', 'ORA.3']);
  });

  it('keeps the repeated name apart when the order does not settle it', () => {
    // 개수가 다르다
    const a = merge(db('PG', ['id', 'ID']), db('ORA', ['ID', 'ID', 'ID']), db('ORA2', ['ID', 'ID', 'ID']));
    expect(a.names).toEqual(['CONNECTION', 'id', 'ID', 'ID', 'ID', 'ID']);
    expect(a.rows).toEqual([
      ['PG', 'PG.0', 'PG.1', '-', '-', '-'],
      ['ORA', '-', '-', 'ORA.0', 'ORA.1', 'ORA.2'],
      ['ORA2', '-', '-', 'ORA2.0', 'ORA2.1', 'ORA2.2'],
    ]);
    // 나뉜 결과끼리 순서가 다르다
    const b = merge(db('PG', ['id', 'ID']), db('MY', ['ID', 'id']), db('ORA', ['ID', 'ID']));
    expect(b.rows).toEqual([['PG', 'PG.0', 'PG.1', '-', '-'], ['MY', 'MY.1', 'MY.0', '-', '-'], ['ORA', '-', '-', 'ORA.0', 'ORA.1']]);
  });

  it('matches by name when the column order differs', () => {
    const { names, rows } = merge(db('PG', ['id', 'name', 'qty']), db('ORA', ['QTY', 'EXTRA', 'ID', 'NAME']));
    expect(names).toEqual(['CONNECTION', 'id', 'name', 'qty', 'EXTRA']);
    expect(rows).toEqual([['PG', 'PG.0', 'PG.1', 'PG.2', '-'], ['ORA', 'ORA.2', 'ORA.3', 'ORA.0', 'ORA.1']]);
  });

  it('ignores failed DBs, also when deciding case sensitivity', () => {
    const { names, rows } = merge(failed('X', ['id', 'ID']), db('PG', ['id'], 2), failed('Y'), db('ORA', ['ID']));
    expect(names).toEqual(['CONNECTION', 'id']);
    expect(rows).toEqual([['PG', 'PG.0'], ['PG', 'PG.0'], ['ORA', 'ORA.0']]);
    expect(mergeMultiRun({ sql: '', time: '', results: [failed('X')] }, 'CONNECTION')).toBeNull();
  });

  it('still renames the connection column only when the exact name is taken', () => {
    expect(merge(db('A', ['CONNECTION']), db('B', ['connection'])).names).toEqual(['#CONNECTION', 'CONNECTION']);
    expect(merge(db('A', ['connection'])).names).toEqual(['CONNECTION', 'connection']);
  });
});
