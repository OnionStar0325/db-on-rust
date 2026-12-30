import { describe, expect, it } from 'vitest';
import type { DatabaseKind } from '../types';
import { loadTestBuiltins, readBuiltins, BUILTIN_KINDS } from '../testBuiltins';
import { callAt, chooseForm, parseForm } from './signatureHelp';
import { builtinNameAt, builtinSignature, formBeside } from '../components/builtinHelp';

const sets = loadTestBuiltins();

/** `|` 자리의 함수와 지금 인자 글자 */
const at = (kind: DatabaseKind, sql: string): string | null => {
  const offset = sql.indexOf('|');
  const hit = callAt(sql.replace('|', ''), offset, sets[kind]);
  if (!hit) return null;
  const c = chooseForm(hit.fn, hit.call);
  if (!c) return `${hit.fn.name}: ?`;
  const f = c.forms[c.active];
  return `${hit.fn.name}: ${c.param < 0 ? '-' : f.label.slice(f.params[c.param].start, f.params[c.param].end)}`;
};

describe('argument shapes', () => {
  const params = (label: string) => parseForm(label).params.map((p) => label.slice(p.start, p.end));
  it('splits at commas and separator words', () => {
    expect(params('NVL(expr1, expr2)')).toEqual(['expr1', 'expr2']);
    expect(params('CAST(expr AS type)')).toEqual(['expr', 'AS type']);
    expect(params('PI()')).toEqual([]);
    expect(params('SUBSTR(char, position [, substring_length])')).toEqual(['char', 'position', 'substring_length']);
    expect(params('X(a ({b, c}), d)')).toEqual(['a ({b, c})', 'd']);
    // 인자를 담은 대괄호 뒤의 선택 구문은 그 인자가 아니다
    expect(params("LISTAGG([ALL | DISTINCT] expr [, 'delimiter'] [ON OVERFLOW {ERROR | TRUNCATE}])")).toEqual([expect.stringContaining('expr'), "'delimiter'"]);
    expect(params("F('a, b', c)")).toEqual(["'a, b'", 'c']);
  });
  it('finds repeated arguments', () => {
    expect(parseForm('CONCAT(X, ...)').repeat).toEqual([0, 0]);
    expect(parseForm('COALESCE(expr [, expr]...)').repeat).toEqual([1, 1]);
    expect(parseForm('JSON_SET(json_doc, path, val [, path, val]...)').repeat).toEqual([3, 4]);
  });
  it('every documented shape can be split', () => {
    for (const kind of BUILTIN_KINDS) {
      for (const f of readBuiltins(kind).functions) {
        for (const form of f.forms ?? []) {
          const p = parseForm(form);
          for (const { start, end } of p.params) {
            expect(end, `${kind} ${form}`).toBeGreaterThan(start);
            expect(form.slice(start, end).trim(), `${kind} ${form}`).toMatch(/[\w'"*:$@]/);
          }
          if (p.repeat) expect(p.repeat[1], `${kind} ${form}`).toBeLessThan(p.params.length);
        }
      }
    }
  });
});

describe('active argument', () => {
  it('counts commas', () => {
    expect(at('oracle', 'SELECT NVL(| FROM t')).toBe('NVL: expr1');
    expect(at('oracle', 'SELECT NVL(a, |) FROM t')).toBe('NVL: expr2');
    expect(at('oracle', 'SELECT NVL(a, b)| FROM t')).toBeNull();
    expect(at('oracle', 'SELECT |NVL(a, b) FROM t')).toBeNull();
  });
  it('handles nested calls and grouping parentheses', () => {
    expect(at('oracle', 'SELECT NVL(TO_CHAR(d, |), 1) FROM t')).toMatch(/^TO_CHAR/);
    expect(at('oracle', "SELECT NVL(TO_CHAR(d, 'x'), |1) FROM t")).toBe('NVL: expr2');
    expect(at('oracle', 'SELECT NVL((a + |b) * 2, 1) FROM t')).toBe('NVL: expr1');
    expect(at('oracle', 'SELECT NVL(CASE WHEN a IN (1, |2) THEN 1 END, 1) FROM t')).toBe('NVL: expr1');
    // 서브쿼리와 사용자 함수 안은 바깥 함수의 인자가 아니다
    expect(at('oracle', 'SELECT NVL((SELECT a, |b FROM t), 1) FROM t')).toBeNull();
    expect(at('oracle', 'SELECT NVL(my_fn(a, |b), 1) FROM t')).toBeNull();
    expect(at('oracle', 'SELECT NVL(hr.nvl(a, |b), 1) FROM t')).toBeNull();
  });
  it('ignores commas in strings, quoted names and comments', () => {
    expect(at('oracle', "SELECT NVL('a, b', |) FROM t")).toBe('NVL: expr2');
    expect(at('oracle', "SELECT NVL('it''s, |', 1) FROM t")).toBe('NVL: expr1');
    expect(at('oracle', 'SELECT NVL("a, b", |) FROM t')).toBe('NVL: expr2');
    expect(at('oracle', 'SELECT NVL(a /* , , */ -- , ,\n, |) FROM t')).toBe('NVL: expr2');
    expect(at('mysql', "SELECT IFNULL('it\\'s, ', |) FROM t")).toBe('IFNULL: expr2');
    expect(at('mysql', 'SELECT IFNULL(a # x, (\n, |) FROM t')).toBe('IFNULL: expr2');
    expect(at('postgres', 'SELECT nullif($$a, (b$$, |) FROM t')).toBe('NULLIF: value2');
  });
  it('understands words that separate arguments', () => {
    expect(at('oracle', 'SELECT CAST(a AS |) FROM t')).toMatch(/^CAST: AS /);
    expect(at('oracle', 'SELECT CAST(|a AS NUMBER) FROM t')).toBe('CAST: expr');
    expect(at('oracle', 'SELECT EXTRACT(YEAR FROM |) FROM t')).toMatch(/^EXTRACT: FROM/);
    expect(at('postgres', 'SELECT extract(year FROM |) FROM t')).toMatch(/^EXTRACT: FROM/);
    expect(at('mysql', "SELECT GROUP_CONCAT(a ORDER BY b SEPARATOR |) FROM t")).toMatch(/^GROUP_CONCAT: SEPARATOR/);
    expect(at('mysql', 'SELECT CONVERT(a USING |) FROM t')).toBe('CONVERT: USING transcoding_name');
    expect(at('mysql', 'SELECT CONVERT(a, |) FROM t')).toBe('CONVERT: type');
    expect(at('mssql', "SELECT TRIM('x' FROM |) FROM t")).toMatch(/^TRIM: .*string/);
    expect(at('mssql', 'SELECT TRIM(|) FROM t')).toMatch(/^TRIM: string/);
    expect(at('postgres', 'SELECT position(a IN |) FROM t')).toMatch(/^POSITION: IN/);
  });
  it('stays on repeated arguments', () => {
    expect(at('sqlite', 'SELECT coalesce(a, b, c, d, |) FROM t')).toMatch(/^COALESCE: Y/);
    expect(at('mysql', 'SELECT JSON_SET(d, p, v, p2, |) FROM t')).toBe('JSON_SET: val');
    expect(at('mysql', 'SELECT JSON_SET(d, p, v, p2, v2, |) FROM t')).toBe('JSON_SET: path');
    expect(at('oracle', 'SELECT COALESCE(a, b, c, |) FROM t')).toBe('COALESCE: expr');
  });
  it('picks the shape that fits', () => {
    expect(at('postgres', "SELECT substring(name, 1, |) FROM t")).toMatch(/^(SUBSTRING): /);
    expect(at('sqlite', 'SELECT log(2, |) FROM t')).toBe('LOG: X');
    expect(at('sqlite', 'SELECT round(a, |) FROM t')).toBe('ROUND: Y');
    // 인자가 너무 많으면 아무 것도 강조하지 않는다
    expect(at('sqlite', 'SELECT abs(a, |) FROM t')).toBe('ABS: -');
  });
  it('is not confused by types, column lists and INSERT', () => {
    expect(at('mysql', 'CREATE TABLE t (a CHAR(|10))')).toBeNull();
    expect(at('oracle', 'CREATE TABLE t (a NUMBER(1), d TIMESTAMP(|6))')).toBeNull();
    expect(at('mysql', 'INSERT INTO t (a, b) VALUES (1, |2)')).toBeNull();
    expect(at('mysql', 'INSERT INTO t (a) VALUES (1) ON DUPLICATE KEY UPDATE a = VALUES(|a)')).toMatch(/^VALUES/);
    expect(at('oracle', 'INSERT INTO log (a, |b) VALUES (1, 2)')).toBeNull();
    expect(at('oracle', 'WITH rank (a, |b) AS (SELECT 1, 2 FROM dual) SELECT * FROM rank')).toBeNull();
    expect(at('oracle', 'SELECT RANK() OVER (PARTITION BY a, |b) FROM t')).toBeNull();
    expect(at('oracle', 'SELECT pkg.nvl(a, |b) FROM t')).toBeNull();
  });
  it('uses only the functions of the connected database', () => {
    expect(at('postgres', 'SELECT nvl(a, |b) FROM t')).toBeNull();
    expect(at('mssql', 'SELECT NOW(|) FROM t')).toBeNull();
    expect(at('mssql', 'SELECT DATEADD(day, |1, d) FROM t')).toMatch(/^DATEADD: number/);
  });
});

describe('hover target', () => {
  const name = (kind: DatabaseKind, sql: string) => {
    const offset = sql.indexOf('|');
    const hit = builtinNameAt(sql.replace('|', ''), offset, sets[kind]);
    return hit ? sql.replace('|', '').slice(hit.start, hit.end) : null;
  };
  it('finds functions, including ones without parentheses', () => {
    expect(name('oracle', 'SELECT nv|l(a, 1) FROM t')).toBe('nvl');
    expect(name('oracle', 'SELECT SYS|DATE FROM dual')).toBe('SYSDATE');
    expect(name('mssql', 'SELECT @@ROW|COUNT')).toBe('@@ROWCOUNT');
    expect(name('postgres', 'SELECT current|_date')).toBe('current_date');
    expect(name('postgres', 'SELECT * FROM generate|_series(1, 3) g')).toBe('generate_series');
  });
  it('leaves columns, date parts, strings and comments alone', () => {
    expect(name('oracle', 'SELECT l|ength FROM t')).toBeNull();
    expect(name('oracle', 'SELECT t.nv|l FROM t')).toBeNull();
    expect(name('mssql', 'SELECT DATEADD(da|y, 1, d)')).toBeNull();
    expect(name('oracle', "SELECT 'nv|l(a)' FROM t")).toBeNull();
    expect(name('oracle', 'SELECT 1 -- nv|l(a)\nFROM t')).toBeNull();
    expect(name('oracle', 'SELECT a AS us|er FROM t')).toBeNull();
    expect(name('postgres', 'SELECT nv|l(a, 1)')).toBeNull();
  });
});

describe('signature help result', () => {
  const ctx = (kind: DatabaseKind) => ({ kind: () => kind, lang: () => 'en', t: () => ((k: string) => k) as any });
  it('looks at the statement under the cursor only', async () => {
    const sql = 'SELECT NVL(a, 1) FROM t;\nSELECT NVL(b, ';
    const r = await builtinSignature(ctx('oracle'), sql, sql.length);
    expect(r?.signatures[0].label).toBe('NVL(expr1, expr2)');
    expect(r?.activeParameter).toBe(1);
    expect(await builtinSignature(ctx('oracle'), sql, 3)).toBeNull();
    expect(await builtinSignature(ctx('custom'), sql, sql.length)).toBeNull();
  });
  it('keeps the shape the user picked while it fits', async () => {
    const sql = 'SELECT round(a';
    const first = (await builtinSignature(ctx('sqlite'), sql, sql.length))!;
    expect(first.activeSignature).toBe(0);
    const kept = await builtinSignature(ctx('sqlite'), sql, sql.length, { ...first, activeSignature: 1 });
    expect(kept?.activeSignature).toBe(1);
  });
  it('shortens long shapes in the completion list', () => {
    expect(formBeside('NVL', 'NVL(expr1, expr2)')).toBe('(expr1, expr2)');
    expect(formBeside('SYSDATE', 'SYSDATE')).toBeUndefined();
    expect(formBeside('X', `X(${'a'.repeat(200)})`)!.length).toBe(48);
  });
});
