import { afterEach, describe, expect, it, vi } from 'vitest';
import { classifyWrites, isMutating, isUnboundedWrite, splitOptionsFor, splitStatements, statementAtOffset } from './sqlStatements';

const texts = (sql: string, kind?: string) => splitStatements(sql, splitOptionsFor(kind)).map((s) => s.text);

describe('splitStatements', () => {
  it('splits on semicolons outside strings, identifiers and comments', () => {
    expect(texts("SELECT 'a;b' FROM t; -- x;\nSELECT \"c;d\"; /* ; */ SELECT 3")).toEqual([
      "SELECT 'a;b' FROM t",
      "-- x;\nSELECT \"c;d\"",
      '/* ; */ SELECT 3',
    ]);
  });

  it('drops comment-only pieces', () => {
    expect(texts('SELECT 1; -- only a comment')).toEqual(['SELECT 1']);
  });

  it('keeps PL/SQL blocks together until a slash line (Oracle)', () => {
    expect(texts('BEGIN\n  a;\n  b;\nEND;\n/\nSELECT 1 FROM DUAL', 'oracle')).toEqual(['BEGIN\n  a;\n  b;\nEND;', 'SELECT 1 FROM DUAL']);
  });

  it('splits T-SQL batches on GO lines', () => {
    expect(texts('CREATE PROCEDURE p AS BEGIN SELECT 1; SELECT 2; END\nGO\nSELECT 3', 'mssql')).toEqual([
      'CREATE PROCEDURE p AS BEGIN SELECT 1; SELECT 2; END',
      'SELECT 3',
    ]);
  });

  it('skips PostgreSQL dollar-quoted bodies', () => {
    expect(texts('CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; $$ LANGUAGE sql; SELECT 2', 'postgres')).toEqual([
      'CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; $$ LANGUAGE sql',
      'SELECT 2',
    ]);
  });

  it('follows MySQL DELIMITER', () => {
    expect(texts('DELIMITER //\nCREATE PROCEDURE p() BEGIN SELECT 1; END//\nDELIMITER ;\nSELECT 2;', 'mysql')).toEqual([
      'CREATE PROCEDURE p() BEGIN SELECT 1; END',
      'SELECT 2',
    ]);
  });
});

describe('statementAtOffset', () => {
  it('returns the statement under the cursor', () => {
    const sql = 'SELECT 1;\nSELECT 2;';
    expect(statementAtOffset(sql, sql.indexOf('2'))?.text).toBe('SELECT 2');
    expect(statementAtOffset(sql, 0)?.text).toBe('SELECT 1');
  });
});

describe('write detection', () => {
  it('isUnboundedWrite flags UPDATE/DELETE without WHERE', () => {
    expect(isUnboundedWrite('DELETE FROM t')).toBe(true);
    expect(isUnboundedWrite('update t set a = 1 where id = 1')).toBe(false);
    expect(isUnboundedWrite('SELECT * FROM t')).toBe(false);
  });

  it('isMutating (offline fallback) looks at the first word', () => {
    expect(isMutating('  -- c\nINSERT INTO t VALUES (1)')).toBe(true);
    expect(isMutating('SELECT 1')).toBe(false);
  });
});

describe('classifyWrites', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('uses the server rule', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ writes: [true, false] }), { status: 200 })));
    expect(await classifyWrites('postgres', ['WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d', 'SELECT 1'])).toEqual([true, false]);
  });

  it('falls back to the first-word check when the server cannot answer', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('offline'); }));
    expect(await classifyWrites('postgres', ['DELETE FROM t', 'SELECT 1'])).toEqual([true, false]);
  });
});

describe('statementAtOffset without splitting the whole text', () => {
  /** 문장을 모두 나눈 뒤 찾던 이전 구현 */
  const previous = (sql: string, offset: number, kind?: string) => {
    const list = splitStatements(sql, splitOptionsFor(kind));
    let best = null;
    for (const s of list) {
      if (offset >= s.start && offset <= s.end + 1) return s;
      if (s.start <= offset) best = s;
    }
    return best ?? list[0] ?? null;
  };
  it('finds the same statement at every offset, in any order', () => {
    const scripts = [
      '', '  ', '-- c', ';;', 'a;b;c', '\n\nSELECT 1 ;  \n\n SELECT 2;\n-- end\n', "SELECT ';' ; SELECT \"x;y\"\n;SELECT 3",
      'BEGIN\n a;\nEND;\n/\nSELECT 1 FROM t;SELECT 2', 'SELECT 1\nGO\nCREATE PROC p AS SELECT 1; SELECT 2\nGO\nSELECT 3',
      'DO $$ a; b $$; SELECT 1', 'DELIMITER //\nCREATE PROCEDURE p() BEGIN a; END//\nDELIMITER ;\nSELECT 1;',
    ];
    for (const kind of [undefined, 'oracle', 'mssql', 'postgres', 'mysql'])
      for (const sql of scripts) {
        const offsets = Array.from({ length: sql.length + 3 }, (_, i) => i);
        for (const o of [...offsets, ...offsets.reverse()]) expect(statementAtOffset(sql, o, splitOptionsFor(kind))).toEqual(previous(sql, o, kind));
      }
  });
});
