import { afterEach, describe, expect, it, vi } from 'vitest';
import { cursorObjectAt } from './cursorObject';
import { plainQQuotes } from './qQuote';
import { nameOccurrences } from './sqlOccurrences';
import { classifyWrites, isMutating, isUnboundedWrite, runsToCompletion, splitOptionsFor, splitStatements, statementAtOffset } from './sqlStatements';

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

  it('does not split inside Oracle q quotes', () => {
    const all = ["q'[It's; x]'", "q'{a';'b}'", "Q'(;')'", "nq'<;'>'", "NQ'!;'!'", "q'|\n/\n;'|'", "q'가;'가'"];
    for (const q of all) {
      expect(texts(`SELECT ${q} s FROM dual;SELECT 2 FROM dual`, 'oracle'), q).toEqual([`SELECT ${q} s FROM dual`, 'SELECT 2 FROM dual']);
      expect(texts(`BEGIN x(${q}); END;\n/\nSELECT 2 FROM dual`, 'oracle'), q).toEqual([`BEGIN x(${q}); END;`, 'SELECT 2 FROM dual']);
    }
    // 이름 끝의 q, 문자열과 주석 안의 q, 짝이 없는 q 따옴표는 전과 같다
    for (const s of ["SELECT seq'[a';SELECT 2", "SELECT 'q''[';SELECT ']'", "-- q'[\nSELECT 1;SELECT ']'", "SELECT q' a';SELECT 2", "SELECT q'[a';SELECT 2"]) {
      expect(texts(s, 'oracle'), s).toHaveLength(2);
    }
  });

  it('q quotes are Oracle only', () => {
    for (const kind of [undefined, 'mssql', 'mysql', 'postgres', 'sqlite']) {
      expect(texts("SELECT q'[a';SELECT ']'", kind), kind).toEqual(["SELECT q'[a'", "SELECT ']'"]);
    }
  });

  it('keeps WITH FUNCTION and its query together (Oracle)', () => {
    const f = 'WITH FUNCTION f RETURN NUMBER IS v NUMBER;\nBEGIN\n  IF 1 = 1 THEN NULL; END IF;\n  SELECT 1 INTO v FROM dual; RETURN v; END f;\nSELECT f FROM dual';
    expect(texts(`SELECT 0 FROM dual;${f};\nSELECT 2 FROM dual`, 'oracle')).toEqual(['SELECT 0 FROM dual', f, 'SELECT 2 FROM dual']);
    expect(texts('WITH function AS (SELECT 1) SELECT 2;SELECT 3', 'postgres')).toHaveLength(2);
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

describe('q quotes under the cursor', () => {
  const sql = "SELECT 1 FROM a;\nSELECT q'[It's; ok]' s, e.ename FROM emp e WHERE e.ename = 'x';\nSELECT 3 FROM c";
  it('every offset of the statement finds the whole statement', () => {
    const start = sql.indexOf('SELECT q');
    const end = sql.indexOf(";\nSELECT 3");
    for (let i = start + 1; i <= end; i++) expect(statementAtOffset(sql, i, { plsql: true })?.text).toBe(sql.slice(start, end));
  });
  it('names after a q quote are still names', () => {
    const at = sql.indexOf('ename');
    expect(nameOccurrences(sql, at, at + 5, { plsql: true })).toHaveLength(2);
    const stmt = sql.slice(sql.indexOf('SELECT q'), sql.indexOf(';\nSELECT 3'));
    expect(cursorObjectAt(stmt, stmt.indexOf('ename') + 1, new Set(), { plsql: true })).toEqual({ type: 'column', column: 'ename', tables: [{ schema: null, name: 'emp' }] });
    expect(plainQQuotes("a q'[It's]' || Nq'!x!' -- q'[y]'")).toBe("a '_[It_s]' || 'q_!x!' -- q'[y]'");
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

describe('runsToCompletion', () => {
  it('is true for Oracle DDL and every kind of PL/SQL', () => {
    for (const sql of [
      'CREATE TABLE t (a NUMBER)',
      '-- select\n/* update */ drop table t purge',
      'ALTER TABLE t ADD b NUMBER',
      'truncate table t',
      "COMMENT ON TABLE t IS 'select'",
      'GRANT SELECT ON t TO u',
      'BEGIN p; END;',
      'DECLARE x NUMBER; BEGIN NULL; END;',
      '<<b>> BEGIN NULL; END;',
      'CALL p()',
      'exec p',
    ]) {
      expect(runsToCompletion('oracle', sql), sql).toBe(true);
    }
  });
  it('is false for Oracle queries and DML, whatever words they contain', () => {
    for (const sql of [
      'SELECT * FROM t FOR UPDATE',
      "SELECT 'BEGIN' FROM dual",
      '-- BEGIN\nSELECT 1 FROM dual',
      '/* CREATE TABLE */ UPDATE t SET a = 1',
      'WITH FUNCTION f RETURN NUMBER IS BEGIN RETURN 1; END; SELECT f FROM dual',
      "INSERT INTO t VALUES ('DROP TABLE t')",
      'DELETE FROM t',
      'MERGE INTO t USING d ON (1 = 1) WHEN MATCHED THEN DELETE',
      'SELECT created FROM begin_t',
      'EXPLAIN PLAN FOR SELECT 1 FROM dual',
    ]) {
      expect(runsToCompletion('oracle', sql), sql).toBe(false);
    }
  });
  it('is false for other databases', () => {
    for (const kind of ['postgres', 'mysql', 'mssql', 'sqlite'] as const) expect(runsToCompletion(kind, 'CREATE TABLE t (a INT)')).toBe(false);
  });
});
