import { describe, expect, it } from 'vitest';
import type { ColumnMeta, DataValue, MultiDbResult, MultiDbRun } from '../types';
import { canonicalNumber } from './canonicalNumber';
import { textOf } from './dataValue';
import { parseResultResponse } from './losslessJson';
import { mergeMultiRun } from './multiMerge';
import {
  CompareOptions, DiffStatus, autoKeys, buildLines, columnIdsOf, compareSources, countRows, lineCell, linesToTsv, prepareDiff, usableKeys,
} from './multiDiff';

const NULL: DataValue = { type: 'Null' };
const cell = (v: unknown): DataValue => {
  if (v === null) return NULL;
  if (typeof v === 'number') return { type: Number.isInteger(v) ? 'Int' : 'Float', value: v };
  if (typeof v === 'string') return { type: 'Text', value: v };
  return v as DataValue;
};
const time = (value: string): DataValue => ({ type: 'DateTime', value });

/** 'ID:Integer' 형식으로 컬럼을 적는다 (형식이 없으면 Text) */
const db = (name: string, cols: string[], rows: unknown[][], more: Partial<MultiDbResult> = {}): MultiDbResult => ({
  connectionId: name,
  connectionName: name,
  color: '#000',
  success: true,
  error: null,
  data: {
    columns: cols.map((c): ColumnMeta => {
      const [n, type = 'Text'] = c.split(':');
      return { name: n, data_type: type, raw_type_name: type, is_nullable: true, is_primary_key: false };
    }),
    rows: rows.map((r) => ({ values: r.map(cell) })),
    total_rows: rows.length,
    affected_rows: 0,
    execution_time_ms: 1,
  },
  ...more,
});
const failed = (name: string): MultiDbResult => ({ connectionId: name, connectionName: name, color: '#000', success: false, data: null, error: 'ORA-00942' });
const runOf = (...results: MultiDbResult[]): MultiDbRun => ({ sql: 'select', time: '', results });

const STRICT: CompareOptions = { emptyAsNull: false, trimTrailing: false, ignoreFraction: false };
const ALL = new Set<DiffStatus>(['diff', 'missing', 'extra', 'unknown', 'same']);

const compare = (run: MultiDbRun, keys: string[], o: Partial<CompareOptions> = {}, excluded: string[] = [], limit?: number) => {
  const input = prepareDiff(run, null, limit);
  const result = compareSources(input, keys.map((k) => `0:${k}`), excluded.map((k) => `0:${k}`), { ...STRICT, ...o });
  if (!result.ok) throw new Error('bad keys');
  const targets = input.sources.map((_s, i) => i).slice(1);
  return { input, rows: result.rows, targets, counts: countRows(result.rows, targets) };
};
/** 한 값만 다른 두 DB 를 비교해 같은지 */
const sameValue = (type: string, a: unknown, b: unknown, o: Partial<CompareOptions> = {}, typeB = type) =>
  compare(runOf(db('A', ['id:Integer', `v:${type}`], [[1, a]]), db('B', ['id:Integer', `v:${typeB}`], [[1, b]])), ['id'], o).counts.same === 1;

describe('row matching', () => {
  const run = runOf(
    db('DEV', ['ID:Integer', 'NAME', 'QTY:Integer'], [[1, 'a', 1], [2, 'b', 2], [3, 'c', 3]]),
    db('STG', ['id:Integer', 'name', 'qty:Integer'], [[4, 'd', 4], [2, 'B', 20], [1, 'a', 1]]),
    db('PRD', ['id:Integer', 'name', 'qty:Integer'], [[1, 'a', 1], [2, 'b', 2], [3, 'c', 30]]),
  );

  it('classifies rows per target and ignores row order and column name case', () => {
    const { rows, counts } = compare(run, ['id']);
    expect(rows.map((r) => [r.key[0], r.status.slice(1)])).toEqual([
      ['1', ['same', 'same']],
      ['2', ['diff', 'same']],
      ['3', ['missing', 'diff']],
      ['4', ['extra', null]],
    ]);
    // 행 3 은 STG 에서 누락, PRD 에서 값 다름: 두 상태에 모두 센다
    expect(counts).toEqual({ diff: 2, missing: 1, extra: 1, unknown: 0, same: 1 });
  });

  it('counts only the chosen targets', () => {
    const { rows } = compare(run, ['id']);
    expect(countRows(rows, [2])).toEqual({ diff: 1, missing: 0, extra: 0, unknown: 0, same: 2 });
  });

  it('lists one line per differing column and one per missing or added row', () => {
    const { input, rows, targets } = compare(run, ['id']);
    const { lines } = buildLines(input, rows, { statuses: new Set<DiffStatus>(['diff', 'missing', 'extra']), targets, column: null });
    expect(lines.map((l) => `${l.row.key[0]} ${l.status} ${l.col < 0 ? '-' : input.columns[l.col].name}`)).toEqual([
      '2 diff NAME', '2 diff QTY', '3 diff QTY', '3 missing -', '4 extra -',
    ]);
    // 값이 다른 줄에서 그 행이 없는 DB 는 "행 없음"
    expect([0, 1, 2].map((i) => lineCell(input, lines[2], i).state)).toEqual(['value', 'absent', 'value']);
    expect([0, 1, 2].map((i) => lineCell(input, lines[2], i).differs)).toEqual([false, false, true]);
  });

  it('filters by status, target, column and text', () => {
    const { input, rows } = compare(run, ['id']);
    const list = (f: Partial<Parameters<typeof buildLines>[2]>) =>
      buildLines(input, rows, { statuses: ALL, targets: [1, 2], column: null, ...f }).lines.map((l) => `${l.row.key[0]} ${l.status}`);
    expect(list({ statuses: new Set<DiffStatus>(['same']) })).toEqual(['1 same']);
    expect(list({ targets: [2], statuses: new Set<DiffStatus>(['diff', 'missing', 'extra']) })).toEqual(['3 diff']);
    expect(list({ column: input.columns.findIndex((c) => c.id === '0:name') })).toEqual(['2 diff']);
    expect(list({ text: '30' })).toEqual(['3 diff']);
  });

  it('caps the list and says so', () => {
    const { input, rows, targets } = compare(run, ['id']);
    expect(buildLines(input, rows, { statuses: ALL, targets, column: null }, 2)).toMatchObject({ capped: true, lines: { length: 2 } });
  });

  it('uses the chosen baseline', () => {
    const input = prepareDiff(run, 'PRD');
    expect(input.sources.map((s) => s.name)).toEqual(['PRD', 'DEV', 'STG']);
  });
});

describe('keys', () => {
  it('picks the primary key when every result has it, whatever the case', () => {
    const input = prepareDiff(runOf(db('A', ['ID', 'V'], []), db('B', ['v', 'id'], [])), null);
    expect(autoKeys(input, ['Id'])).toEqual(['0:id']);
    expect(autoKeys(input, [])).toBeNull();
    expect(autoKeys(input, ['ID', 'SEQ'])).toBeNull();
    expect(autoKeys(prepareDiff(runOf(db('A', ['ID'], []), db('B', ['V'], [])), null), ['ID'])).toBeNull();
  });

  it('keeps composite key parts apart', () => {
    const { counts } = compare(runOf(db('A', ['a', 'b'], [['x', 'yz'], ['1:x', 'y']]), db('B', ['a', 'b'], [['xy', 'z'], ['1:x', 'y']])), ['a', 'b']);
    expect(counts).toMatchObject({ missing: 1, extra: 1, same: 1 });
  });

  it('stops on duplicate and NULL keys and reports them per DB', () => {
    const input = prepareDiff(runOf(db('A', ['id', 'v'], [['1', 'a'], ['2', 'b']]), db('B', ['id', 'v'], [['1', 'a'], ['1', 'b'], ['1', 'c'], [null, 'd']])), null);
    expect(compareSources(input, ['0:id'], [], STRICT)).toEqual({
      ok: false,
      bad: [{ source: 1, duplicates: [{ key: ['1'], count: 3 }], duplicateTotal: 1, nulls: [{ key: [null], count: 1 }], nullTotal: 1 }],
    });
  });

  it('stops when only one part of a composite key is NULL', () => {
    const input = prepareDiff(runOf(db('A', ['a', 'b'], [['1', null]]), db('B', ['a', 'b'], [['1', 'x']])), null);
    expect(compareSources(input, ['0:a', '0:b'], [], STRICT)).toMatchObject({ ok: false, bad: [{ source: 0, nulls: [{ key: ['1', null] }] }] });
  });

  it('does not treat an empty string key as NULL', () => {
    const run = runOf(db('A', ['id'], [['']]), db('B', ['id'], [['']]));
    expect(compare(run, ['id'], { emptyAsNull: true }).counts.same).toBe(1);
  });

  it('finds keys that become duplicates when trailing spaces are ignored', () => {
    const input = prepareDiff(runOf(db('A', ['id'], [['a'], ['a ']]), db('B', ['id'], [['a']])), null);
    expect(compareSources(input, ['0:id'], [], STRICT).ok).toBe(true);
    expect(compareSources(input, ['0:id'], [], { ...STRICT, trimTrailing: true }).ok).toBe(false);
  });

  it('matches numeric keys written differently', () => {
    const run = runOf(db('A', ['id:Integer'], [[1]]), db('B', ['id:Float'], [[{ type: 'Text', value: '1.0000000000000000' }]]));
    expect(compare(run, ['id']).counts.same).toBe(1);
  });
});

describe('values', () => {
  it('numbers compare by value, not notation or floating point', () => {
    expect(sameValue('Float', 1, { type: 'Text', value: '1.00000000000000000000' })).toBe(true);
    expect(sameValue('Integer', 1, 1.0, {}, 'Float')).toBe(true);
    expect(sameValue('Float', 0.5, { type: 'Text', value: '.50' })).toBe(true);
    expect(sameValue('Float', { type: 'Text', value: '0.12345678901234567891' }, { type: 'Text', value: '0.12345678901234567892' })).toBe(false);
    expect(sameValue('Float', { type: 'Text', value: '12345678901234567890' }, { type: 'Text', value: '12345678901234567891' })).toBe(false);
  });

  it('text that looks like a number stays text', () => {
    expect(sameValue('Text', '1', '1.0')).toBe(false);
    expect(sameValue('Text', '007', '7')).toBe(false);
  });

  it('NULL and empty string differ unless asked otherwise', () => {
    expect(sameValue('Text', null, '')).toBe(false);
    expect(sameValue('Text', null, '', { emptyAsNull: true })).toBe(true);
    expect(sameValue('Text', null, null)).toBe(true);
    expect(sameValue('Text', null, 'NULL')).toBe(false);
    expect(sameValue('Integer', null, 0, { emptyAsNull: true })).toBe(false);
  });

  it('trailing spaces count unless ignored; leading spaces always count', () => {
    expect(sameValue('Text', 'a', 'a  ')).toBe(false);
    expect(sameValue('Text', 'a', 'a  ', { trimTrailing: true })).toBe(true);
    expect(sameValue('Text', 'a', ' a', { trimTrailing: true })).toBe(false);
    expect(sameValue('Text', null, '  ', { trimTrailing: true, emptyAsNull: true })).toBe(true);
  });

  it('date precision counts unless ignored', () => {
    const a = time('2026-01-02 03:04:05');
    expect(sameValue('DateTime', a, time('2026-01-02 03:04:05.123456'))).toBe(false);
    expect(sameValue('DateTime', a, time('2026-01-02 03:04:05.123456'), { ignoreFraction: true })).toBe(true);
    expect(sameValue('DateTime', a, time('2026-01-02 03:04:06.1'), { ignoreFraction: true })).toBe(false);
    expect(sameValue('Date', time('2026-01-02'), time('2026-01-02 00:00:00'))).toBe(false);
    expect(sameValue('Date', time('2026-01-02'), time('2026-01-02 00:00:00'), { ignoreFraction: true })).toBe(true);
    // 시간대는 남긴다
    expect(sameValue('DateTime', time('2026-01-02 03:04:05.1+09'), time('2026-01-02 03:04:05+00'), { ignoreFraction: true })).toBe(false);
  });

  it('leaves out excluded columns and columns found in one DB only', () => {
    const run = runOf(db('A', ['id', 'v', 'updated_at', 'only_a'], [['1', 'x', 't1', 'q']]), db('B', ['ID', 'V', 'UPDATED_AT'], [['1', 'x', 't2']]));
    expect(compare(run, ['id']).counts).toMatchObject({ diff: 1 });
    const { input, counts } = compare(run, ['id'], {}, ['updated_at']);
    expect(counts).toMatchObject({ diff: 0, same: 1 });
    expect(input.columns.filter((c) => c.inSources.length < 2)).toEqual([{ id: '0:only_a', name: 'only_a', inSources: [0] }]);
  });

  it('tells repeated column names apart', () => {
    expect(columnIdsOf([{ name: 'ID' }, { name: 'id' }, { name: 'V' }])).toEqual(['0:id', '1:id', '0:v']);
  });
});

describe('columns that differ only in case', () => {
  // 재현: PG 에 id 와 ID 가 함께 있고 Oracle 에는 ID 만 있다
  const pg = db('PG', ['id', 'ID', 'name'], [['1', 'P1', 'a'], ['2', 'P2', 'b']]);
  const pgSwapped = db('PG', ['ID', 'name', 'id'], [['P1', 'a', '1'], ['P2', 'b', '2']]);
  const ora = db('ORA', ['ID', 'NAME'], [['P1', 'a'], ['P2', 'B']]);
  const summary = (run: MultiDbRun, baseId: string | null, keys: string[]) => {
    const input = prepareDiff(run, baseId);
    const result = compareSources(input, keys, [], STRICT);
    if (!result.ok) throw new Error('bad keys');
    return {
      rows: result.rows.map((r) => [r.key[0], r.status[1], (r.diffs[1] ?? []).map((c) => input.columns[c].id)]),
      partial: input.columns.filter((c) => c.inSources.length < 2).map((c) => [c.id, c.name]),
    };
  };

  it('matches that name exactly, whatever the column order, DB order or baseline', () => {
    for (const run of [runOf(pg, ora), runOf(ora, pg), runOf(pgSwapped, ora), runOf(ora, pgSwapped)]) {
      for (const baseId of ['PG', 'ORA', null]) {
        expect(summary(run, baseId, ['0=ID'])).toEqual({
          rows: [['P1', 'same', []], ['P2', 'diff', ['0:name']]],
          partial: [['0=id', 'id']],
        });
      }
    }
  });

  it('applies to every DB, also between DBs that do not have both', () => {
    const input = prepareDiff(runOf(db('A', ['id', 'k'], []), db('B', ['ID', 'K'], []), db('C', ['ID', 'id', 'k'], [])), null);
    expect(input.columns).toEqual([
      { id: '0=id', name: 'id', inSources: [0, 2] },
      { id: '0:k', name: 'k', inSources: [0, 1, 2] },
      { id: '0=ID', name: 'ID', inSources: [1, 2] },
    ]);
  });

  it('ignores DBs that are not compared', () => {
    const lost = { ...failed('X'), data: pg.data };
    expect(prepareDiff(runOf(lost, db('A', ['id'], []), db('B', ['ID'], [])), null).columns.map((c) => c.id)).toEqual(['0:id']);
  });

  it('picks the primary key by exact spelling only', () => {
    const input = prepareDiff(runOf(db('A', ['id', 'ID', 'v'], []), db('B', ['ID', 'id', 'V'], [])), null);
    expect(autoKeys(input, ['ID'])).toEqual(['0=ID']);
    expect(autoKeys(input, ['id'])).toEqual(['0=id']);
    expect(autoKeys(input, ['ID', 'V'])).toEqual(['0=ID', '0:v']);
    expect(autoKeys(input, ['Id'])).toBeNull();
    // 정확히 같은 컬럼이 한 DB 에 없으면 다른 철자로 대신하지 않는다
    expect(autoKeys(prepareDiff(runOf(pg, ora), null), ['id'])).toBeNull();
    expect(autoKeys(prepareDiff(runOf(pg, ora), null), ['ID'])).toEqual(['0=ID']);
  });

  it('does not carry a key chosen in another result over to one of the spellings', () => {
    const plain = prepareDiff(runOf(db('A', ['id'], []), db('B', ['ID'], [])), null);
    const both = prepareDiff(runOf(db('A', ['id', 'ID'], []), db('B', ['id', 'ID'], [])), null);
    expect([usableKeys(plain, ['0:id']), usableKeys(both, ['0:id'])]).toEqual([true, false]);
    expect([usableKeys(plain, ['0=id']), usableKeys(both, ['0=id'])]).toEqual([false, true]);
  });

  it('excludes, filters and copies the two columns separately', () => {
    const run = runOf(db('A', ['k', 'id', 'ID'], [['1', 'x', 'y']]), db('B', ['K', 'ID', 'id'], [['1', 'Y', 'X']]));
    const input = prepareDiff(run, null);
    const linesOf = (excluded: string[], columnId: string | null = null) => {
      const result = compareSources(input, ['0:k'], excluded, STRICT);
      if (!result.ok) throw new Error('bad keys');
      const column = columnId === null ? null : input.columns.findIndex((c) => c.id === columnId);
      return buildLines(input, result.rows, { statuses: ALL, targets: [1], column }).lines;
    };
    const names = (lines: ReturnType<typeof linesOf>) => lines.map((l) => input.columns[l.col].name);
    expect(names(linesOf([]))).toEqual(['id', 'ID']);
    expect(names(linesOf(['0=id']))).toEqual(['ID']);
    expect(names(linesOf(['0=ID']))).toEqual(['id']);
    expect(names(linesOf([], '0=ID'))).toEqual(['ID']);
    const tsv = linesToTsv(input, linesOf([]), [1], {
      status: 'Status', key: 'Key', column: 'Column',
      statuses: { diff: 'D', missing: 'M', extra: 'E', unknown: 'U', same: 'S' },
      states: { present: 'yes', absent: 'no', unknown: '?', noColumn: '-' },
    });
    expect(tsv.split('\r\n').slice(1)).toEqual(['D\t1\tid\tx\tX', 'D\t1\tID\ty\tY']);
  });

  it('exact duplicates alone keep the order rule', () => {
    const input = prepareDiff(runOf(db('A', ['id', 'id'], []), db('B', ['ID', 'ID'], [])), null);
    expect(input.columns.map((c) => [c.id, c.name])).toEqual([['0:id', 'id'], ['1:id', 'id (2)']]);
    expect(autoKeys(input, ['ID'])).toEqual(['0:id']);
  });
});

describe('a name one DB repeats in one spelling', () => {
  // SELECT id, amt AS "ID", name: Oracle 은 앞의 두 컬럼이 모두 ID 다
  const pg = db('PG', ['id', 'ID', 'name'], [['1', '10', 'a'], ['2', '20', 'b']]);
  const ora = db('ORA', ['ID', 'ID', 'NAME'], [['1', '10', 'a'], ['2', '99', 'b']]);
  const LABELS = {
    status: 'Status', key: 'Key', column: 'Column',
    statuses: { diff: 'D', missing: 'M', extra: 'E', unknown: 'U', same: 'S' },
    states: { present: 'yes', absent: 'no', unknown: '?', noColumn: '-' },
  };
  const run2 = (run: MultiDbRun, baseId: string | null, keys: string[], excluded: string[] = [], columnId: string | null = null, text = '') => {
    const input = prepareDiff(run, baseId);
    const result = compareSources(input, keys, excluded, STRICT);
    if (!result.ok) throw new Error('bad keys');
    const column = columnId === null ? null : input.columns.findIndex((c) => c.id === columnId);
    const { lines } = buildLines(input, result.rows, { statuses: new Set<DiffStatus>(['diff', 'missing', 'extra']), targets: [1], column, text });
    return { input, rows: result.rows, tsv: linesToTsv(input, lines, [1], LABELS).split('\r\n').slice(1).filter(Boolean) };
  };

  it('pairs the columns in order for every DB order and baseline', () => {
    for (const run of [runOf(pg, ora), runOf(ora, pg)]) {
      for (const baseId of ['PG', 'ORA']) {
        const { input, tsv } = run2(run, baseId, ['0=id']);
        expect(input.columns.map((c) => [c.id, c.inSources.length])).toEqual([['0=id', 2], ['0=ID', 2], ['0:name', 2]]);
        // 기준이 Oracle 이어도 두 컬럼의 이름이 구분된다
        expect(input.columns.slice(0, 2).map((c) => c.name)).toEqual(['id', 'ID']);
        expect(tsv).toEqual([baseId === 'PG' ? 'D\t2\tID\t20\t99' : 'D\t2\tID\t99\t20']);
      }
    }
  });

  it('follows the column order of the DB that has both spellings', () => {
    const run = runOf(db('PG', ['name', 'ID', 'id'], [['a', '10', '1']]), db('ORA', ['NAME', 'ID', 'ID'], [['a', '11', '1']]));
    expect(run2(run, null, ['0=id']).tsv).toEqual(['D\t1\tID\t10\t11']);
    expect(run2(run, 'ORA', ['0=id']).tsv).toEqual(['D\t1\tID\t11\t10']);
  });

  it('picks the primary key only when the baseline tells which column it is', () => {
    expect(autoKeys(prepareDiff(runOf(pg, ora), 'PG'), ['id'])).toEqual(['0=id']);
    // Oracle 의 PK 이름 ID 는 두 컬럼 중 어느 것인지 알 수 없다: amt 를 키로 잡지 않는다
    expect(autoKeys(prepareDiff(runOf(pg, ora), 'ORA'), ['ID'])).toBeNull();
    expect(autoKeys(prepareDiff(runOf(pg, ora), 'ORA'), ['NAME'])).toEqual(['0:name']);
  });

  it('keys, exclusion, filters and the row detail use the paired column', () => {
    const run = runOf(pg, ora);
    expect(run2(run, null, ['0:name']).tsv).toEqual(['D\tb\tID\t20\t99']);
    expect(run2(run, null, ['0=id'], ['0=ID']).tsv).toEqual([]);
    expect(run2(run, null, ['0:name'], ['0=id']).tsv).toEqual(['D\tb\tID\t20\t99']);
    expect(run2(run, null, ['0=id'], [], '0=ID').tsv).toHaveLength(1);
    expect(run2(run, null, ['0:name'], [], '0=id').tsv).toEqual([]);
    expect(run2(run, null, ['0=id'], [], null, '99').tsv).toHaveLength(1);
    // 상세 화면은 컬럼 ID 로 DB 마다의 값을 찾는다
    const { input, rows } = run2(run, null, ['0=id']);
    const valueAt = (si: number, id: string) => textOf(input.sources[si].rows[rows[1].at[si]].values[input.sources[si].index.get(id)!]);
    expect([valueAt(0, '0=id'), valueAt(1, '0=id'), valueAt(0, '0=ID'), valueAt(1, '0=ID')]).toEqual(['2', '2', '20', '99']);
  });

  it('leaves the columns out of the comparison when the order does not settle it', () => {
    const three = db('ORA', ['ID', 'ID', 'ID', 'NAME'], [['1', '10', '5', 'a']]);
    const input = prepareDiff(runOf(pg, three), null);
    expect(input.columns.filter((c) => c.inSources.length < 2).map((c) => [c.name, c.inSources])).toEqual([
      ['id', [0]], ['ID', [0]], ['ID (1)', [1]], ['ID (2)', [1]], ['ID (3)', [1]],
    ]);
    expect([usableKeys(input, ['0=id']), usableKeys(input, ['0=ID']), usableKeys(input, ['0:name'])]).toEqual([false, false, true]);
    const swapped = prepareDiff(runOf(pg, db('MY', ['ID', 'id', 'name'], []), ora), null);
    expect(swapped.columns.map((c) => [c.name, c.inSources])).toEqual([
      ['id', [0, 1]], ['ID', [0, 1]], ['name', [0, 1, 2]], ['ID (1)', [2]], ['ID (2)', [2]],
    ]);
  });

  it('gives the same columns as the merged grid', () => {
    for (const run of [runOf(pg, ora), runOf(ora, pg)]) {
      expect(mergeMultiRun(run, 'DB')!.columns.slice(1).map((c) => c.name.toLowerCase())).toEqual(prepareDiff(run, null).columns.map((c) => c.name.toLowerCase()));
    }
  });
});

describe('failed and truncated results', () => {
  it('a failed DB is not compared and its rows are not counted as missing', () => {
    const { input, counts } = compare(runOf(failed('DEV'), db('STG', ['id'], [['1']]), db('PRD', ['id'], [['1']])), ['id']);
    expect(input.excluded).toEqual([{ id: 'DEV', name: 'DEV', color: '#000', error: 'ORA-00942' }]);
    expect(input.sources.map((s) => s.name)).toEqual(['STG', 'PRD']);
    expect(counts).toEqual({ diff: 0, missing: 0, extra: 0, unknown: 0, same: 1 });
  });

  it('a result without columns (not a SELECT) is not compared', () => {
    expect(prepareDiff(runOf(db('A', ['id'], []), db('B', [], [])), null).excluded.map((x) => x.name)).toEqual(['B']);
  });

  it('unmatched rows are unconfirmed when the other side was cut off by the row limit', () => {
    const a = db('A', ['id:Integer'], [[1], [2], [9]]);
    const b = db('B', ['id:Integer'], [[1], [3]]);
    const cutB = compare(runOf(a, { ...b, truncated: true }), ['id']);
    // 2, 9 는 B 의 남은 행에 있을 수 있다. 3 은 다 받은 A 에 없으므로 추가가 맞다
    expect(cutB.counts).toEqual({ diff: 0, missing: 0, extra: 1, unknown: 2, same: 1 });
    const cutA = compare(runOf(a, b), ['id'], {}, [], 2);
    expect(cutA.input.sources[0]).toMatchObject({ truncated: true, received: 3 });
    expect(cutA.counts).toEqual({ diff: 0, missing: 1, extra: 0, unknown: 1, same: 1 });
  });
});

describe('copy', () => {
  it('writes the listed lines as TSV and keeps NULL apart from an empty string', () => {
    const { input, rows, targets } = compare(runOf(db('A', ['id', 'v'], [['1', null], ['2', 'x']]), db('B', ['id', 'v'], [['1', '']])), ['id']);
    const { lines } = buildLines(input, rows, { statuses: ALL, targets, column: null });
    const tsv = linesToTsv(input, lines, targets, {
      status: 'Status', key: 'Key', column: 'Column',
      statuses: { diff: 'D', missing: 'M', extra: 'E', unknown: 'U', same: 'S' },
      states: { present: 'yes', absent: 'no', unknown: '?', noColumn: '-' },
    });
    expect(tsv.split('\r\n')).toEqual(['Status\tKey\tColumn\tA\tB', 'D\t1\tv\tNULL\t', 'M\t2\t\tyes\tno']);
  });
});

describe('canonicalNumber', () => {
  it('writes equal numbers the same way', () => {
    for (const [a, b] of [['1.0', '1'], ['1e3', '1000'], ['-0.50', '-.5'], ['0.000', '0'], ['-0', '0'], ['+7', '7'], ['1.5e-7', '0.00000015']]) {
      expect(canonicalNumber(a)).toBe(canonicalNumber(b));
    }
    expect(canonicalNumber('1e999999')).toBe('1e999999');
    for (const s of ['', '.', 'NaN', '$1', '1,000', 'abc']) expect(canonicalNumber(s)).toBeNull();
  });
});

describe('parseResultResponse', () => {
  const body = (values: string) => `{"outcomes":[{"data":{"rows":[{"values":[${values}]}]}}]}`;
  const parse = (values: string): DataValue[] => parseResultResponse(body(values)).outcomes![0].data!.rows[0].values;

  it('keeps big integers that JSON.parse would round', () => {
    const [a, b] = parse('{"type":"Int","value":9007199254740993},{"type":"Int","value":-9223372036854775808}');
    expect(a).toEqual({ type: 'Int', value: 9007199254740992, exact: '9007199254740993' });
    expect(textOf(b)).toBe('-9223372036854775808');
    expect(sameValue('Integer', a, { type: 'Int', value: 9007199254740992 })).toBe(false);
    expect(sameValue('Float', a, { type: 'Text', value: '9007199254740993.0' })).toBe(true);
  });

  it('keeps big integers inside JSON values', () => {
    const [a, b] = parse('{"type":"Json","value":{"id":9007199254740993,"s":"x"}},{"type":"Json","value":{"id":9007199254740992,"s":"x"}}');
    expect(a).toEqual({ type: 'Json', value: { id: 9007199254740992, s: 'x' }, exact: '{"id":9007199254740993,"s":"x"}' });
    expect(sameValue('Json', a, b)).toBe(false);
  });

  it('leaves everything else as JSON.parse reads it', () => {
    const values = String.raw`{"type":"Text","value":"a\\\"9007199254740993\\"},{"type":"Float","value":0.30000000000000004},{"type":"Int","value":9007199254740992},{"type":"Null"}`;
    expect(parse(values)).toEqual(JSON.parse(body(values)).outcomes[0].data.rows[0].values);
    expect(parse(`${values},{"type":"Int","value":9007199254740993}`).slice(0, 4)).toEqual(parse(values));
    expect(() => parseResultResponse('{"a":"b')).toThrow();
  });
});

describe('mergeMultiRun still combines the same run', () => {
  it('puts every successful DB in one grid', () => {
    const merged = mergeMultiRun(runOf(db('A', ['id', 'v'], [['1', 'a']]), failed('B'), db('C', ['id'], [['1']])), 'CONNECTION')!;
    expect(merged.columns.map((c) => c.name)).toEqual(['CONNECTION', 'id', 'v']);
    expect(merged.rows.map((r) => r.values.map(textOf))).toEqual([['A', '1', 'a'], ['C', '1', '']]);
  });
});
