import { describe, expect, it } from 'vitest';
import { cursorObjectAt } from './cursorObject';
import { tokenize } from './sqlAliases';
import { isMssqlDatepart } from './sqlDateparts';
import { nameOccurrences } from './sqlOccurrences';

/** 날짜 부분으로 본 토큰 */
const parts = (sql: string) => {
  const tokens = tokenize(sql);
  return tokens.filter((_, i) => isMssqlDatepart(tokens, i)).map((t) => t.text);
};

describe('isMssqlDatepart', () => {
  it('first argument of the date functions', () => {
    expect(parts('SELECT DATEADD(day, DATEDIFF(day, 0, x), 0), datepart (\n /* c */ Mi -- n\n, x) FROM t')).toEqual(['day', 'day', 'Mi']);
    for (const f of ['DATEADD', 'DATEDIFF', 'DATEDIFF_BIG', 'DATENAME', 'DATEPART', 'DATETRUNC', 'DATE_BUCKET']) {
      expect(parts(`SELECT ${f}(yy, x)`)).toEqual(['yy']);
    }
  });

  it('accepts exactly the dateparts SQL Server accepts for each function', () => {
    const all =
      'year yy yyyy quarter qq q month mm m dayofyear dy y day dd d week wk ww weekday dw w hour hh minute mi n second ss s millisecond ms microsecond mcs nanosecond ns tzoffset tz iso_week isowk isoww'.split(' ');
    const week = ['weekday', 'dw', 'w'];
    const iso = ['iso_week', 'isowk', 'isoww'];
    const tz = ['tzoffset', 'tz'];
    const rejected: Record<string, string[]> = {
      DATEADD: [...iso, ...tz],
      DATEDIFF: [...iso, ...tz],
      DATEDIFF_BIG: [...iso, ...tz],
      DATENAME: [],
      DATEPART: [],
      DATETRUNC: ['nanosecond', 'ns', ...week, ...tz],
      DATE_BUCKET: ['dayofyear', 'dy', 'y', 'microsecond', 'mcs', 'nanosecond', 'ns', ...week, ...iso, ...tz],
    };
    expect(all).toHaveLength(40);
    for (const [f, no] of Object.entries(rejected)) {
      expect(all.filter((p) => !parts(`SELECT ${f}(${p}, x)`).length).sort(), f).toEqual([...no].sort());
    }
  });

  it('follows the datepart list of each function', () => {
    expect(parts('SELECT DATENAME(tz, x), DATEPART(isowk, x), DATETRUNC(iso_week, x), DATEADD(w, 1, x)')).toEqual(['tz', 'isowk', 'iso_week', 'w']);
    expect(parts('SELECT DATEADD(tz, 1, x), DATETRUNC(ns, x), DATE_BUCKET(dy, 1, x), DATEADD(foo, 1, x)')).toEqual([]);
  });

  it('other arguments, quoted, qualified and other functions are names', () => {
    expect(parts('SELECT DATEADD([day], day, "day"), DATEADD(t.day, 1, day), DATEADD((day), 1, x), DATEADD(day + 1, 1, x)')).toEqual([]);
    expect(parts('SELECT dbo.DATEADD(day, 1, x), DAY(day), f(day, 1), day FROM t WHERE month = 1')).toEqual([]);
  });
});

describe('names shared by a datepart and a column', () => {
  const sql = 'SELECT DATEADD(day, day, at), DATEPART(DAY, at) FROM cal WHERE day = 1';
  const starts = [...sql.matchAll(/\bday\b/gi)].map((m) => m.index);
  const same = (i: number, tsql: boolean) => nameOccurrences(sql, starts[i], starts[i] + 3, { tsql })!.map((o) => starts.indexOf(o.start));

  it('are selected apart on SQL Server only', () => {
    expect(same(0, true)).toEqual([0, 2]);
    expect(same(1, true)).toEqual([1, 3]);
    expect(same(0, false)).toEqual([0, 1, 2, 3]);
  });

  it('a datepart is not a column of the table on SQL Server only', () => {
    const column = { type: 'column', column: 'day', tables: [{ schema: null, name: 'cal' }] };
    expect(cursorObjectAt(sql, starts[0] + 1, new Set(), { tsql: true })).toBeNull();
    expect(cursorObjectAt(sql, starts[1] + 1, new Set(), { tsql: true })).toEqual(column);
    expect(cursorObjectAt(sql, starts[0] + 1)).toEqual(column);
  });
});
