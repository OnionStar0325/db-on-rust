import { describe, expect, it } from 'vitest';
import { cursorObjectAt } from './cursorObject';
import { tokenize } from './sqlAliases';
import { isMssqlDatepart, isMysqlDatepart } from './sqlDateparts';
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

describe('isMysqlDatepart', () => {
  const units = (sql: string) => {
    const tokens = tokenize(sql);
    return tokens.filter((_, i) => isMysqlDatepart(tokens, i)).map((t) => t.text);
  };
  const simple = 'microsecond second minute hour day week month quarter year sql_tsi_second sql_tsi_minute sql_tsi_hour sql_tsi_day sql_tsi_week sql_tsi_month sql_tsi_quarter sql_tsi_year'.split(' ');
  const compound = 'second_microsecond minute_microsecond minute_second hour_microsecond hour_second hour_minute day_microsecond day_second day_minute day_hour year_month'.split(' ');
  const formats = ['date', 'time', 'datetime', 'timestamp'];
  const others = ['sql_tsi_microsecond', 'sql_tsi_frac_second', 'sql_tsi_day_hour', 'frac_second', 'month_day', 'foo'];

  it('accepts exactly the units MySQL accepts in each place', () => {
    const all = [...simple, ...compound, ...formats, ...others];
    const places: [string, (u: string) => string, string[]][] = [
      ['TIMESTAMPDIFF', (u) => `TIMESTAMPDIFF(${u}, a, b)`, simple],
      ['TIMESTAMPADD', (u) => `TIMESTAMPADD(${u}, 1, a)`, simple],
      ['GET_FORMAT', (u) => `GET_FORMAT(${u}, 'ISO')`, formats],
      ['EXTRACT', (u) => `EXTRACT(${u} FROM a)`, [...simple, ...compound]],
      ['DATE_ADD', (u) => `DATE_ADD(a, INTERVAL 1 ${u})`, [...simple, ...compound]],
      ['+ INTERVAL', (u) => `a + INTERVAL '1' ${u} AS b`, [...simple, ...compound]],
    ];
    for (const [name, sql, accepted] of places) expect(all.filter((u) => units(`SELECT ${sql(u)} FROM t`).length), name).toEqual(all.filter((u) => accepted.includes(u)));
  });

  it('any layout, nesting and operand', () => {
    expect(units('SELECT TimestampDiff (\n /* c */ Day -- n\n, a, b), EXTRACT(/* c */ Year_Month\nFROM a)')).toEqual(['Day', 'Year_Month']);
    expect(units('SELECT DATE_SUB(a, INTERVAL TIMESTAMPDIFF(HOUR, a, b) MINUTE) + INTERVAL (1 + day) DAY - INTERVAL day DAY')).toEqual(['HOUR', 'MINUTE', 'DAY', 'DAY']);
    expect(units('SELECT a + INTERVAL CASE WHEN day THEN day ELSE day END DAY + INTERVAL -t.day DAY')).toEqual(['DAY', 'DAY']);
    expect(units('SELECT a + INTERVAL IF(x, 1, 2) DAY + INTERVAL 1 + day DAY_HOUR')).toEqual(['DAY', 'DAY_HOUR']);
  });

  it('the same words elsewhere are names', () => {
    expect(units('SELECT TIMESTAMPDIFF(`day`, day, day), TIMESTAMPDIFF(t.day, a, b), TIMESTAMPDIFF((day), a, b), x.TIMESTAMPDIFF(day, a, b)')).toEqual([]);
    expect(units('SELECT DATEDIFF(day, a), DATEADD(day, 1, a), DAY(day), DATE(date), day, t.day FROM t WHERE month = 1')).toEqual([]);
    expect(units('SELECT EXTRACT(`day` FROM a), EXTRACT(DAY FROM day), a + INTERVAL 1 `day`')).toEqual(['DAY']);
    expect(units('SELECT a + INTERVAL 1 DAY day, a + INTERVAL 1 DAY AS day, a + INTERVAL 1 DAY + day, day FROM t')).toEqual(['DAY', 'DAY', 'DAY']);
    expect(units('SELECT INTERVAL(a, 1, day) day, 1 day, a day FROM t day')).toEqual([]);
  });

  it('units and columns of the same name are kept apart on MySQL only', () => {
    const sql = 'SELECT TIMESTAMPADD(DAY, day, at) + INTERVAL 1 DAY, EXTRACT(DAY FROM at) FROM cal WHERE day = 1';
    const starts = [...sql.matchAll(/\bday\b/gi)].map((m) => m.index);
    const same = (i: number, opts: object) => nameOccurrences(sql, starts[i], starts[i] + 3, opts)!.map((o) => starts.indexOf(o.start));
    expect(same(0, { mysql: true })).toEqual([0, 2, 3]);
    expect(same(1, { mysql: true })).toEqual([1, 4]);
    for (const opts of [{}, { tsql: true }, { pg: true }, { plsql: true }]) expect(same(0, opts)).toEqual([0, 1, 2, 3, 4]);

    for (const i of [0, 2, 3]) {
      expect(cursorObjectAt(sql, starts[i] + 1, new Set(), { mysql: true })).toBeNull();
      expect(cursorObjectAt(sql, starts[i] + 1)).toMatchObject({ type: 'column', column: 'DAY' });
    }
    expect(cursorObjectAt(sql, starts[1] + 1, new Set(), { mysql: true })).toMatchObject({ type: 'column', column: 'day' });
  });
});
