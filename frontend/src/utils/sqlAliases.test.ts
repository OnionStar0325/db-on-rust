import { describe, expect, it } from 'vitest';
import { findAliases, nameAt, resolveAlias, tableRefAt } from './sqlAliases';

const at = (sql: string, marker: string, nth = 0) => {
  let i = -1;
  for (let k = 0; k <= nth; k++) i = sql.indexOf(marker, i + 1);
  return i;
};

describe('findAliases / resolveAlias', () => {
  it('resolves table aliases to the table name in FROM / JOIN', () => {
    const sql = 'SELECT e.id, d.name FROM hr.emp e JOIN dept AS d ON d.id = e.dept_id WHERE e.id > 0';
    const e = resolveAlias(sql, 'e', at(sql, 'e.id'))!;
    expect(e.target).toMatchObject({ kind: 'table', text: 'hr.emp', parts: ['hr', 'emp'] });
    expect(sql.slice(e.target.start, e.target.end)).toBe('hr.emp');
    expect(resolveAlias(sql, 'D', at(sql, 'd.name'))!.target.text).toBe('dept');
  });

  it('resolves inline views and picks the innermost scope', () => {
    const sql = 'SELECT a.x FROM (SELECT a.y AS x FROM t1 a) a, t2 b WHERE a.x = b.x';
    const outer = resolveAlias(sql, 'a', at(sql, 'a.x'))!;
    expect(outer.target.kind).toBe('subquery');
    expect(outer.target.text).toBe('(SELECT a.y AS x FROM t1 a)');
    const inner = resolveAlias(sql, 'a', at(sql, 'a.y'))!;
    expect(inner.target.text).toBe('t1');
    expect(resolveAlias(sql, 'b', at(sql, 'b.x'))!.target.text).toBe('t2');
  });

  it('tables without alias, comma lists, quoted names and hints', () => {
    const sql = 'SELECT emp.id FROM emp, "Dept" "D" WITH (NOLOCK), scott.bonus@remote x WHERE 1=1';
    expect(resolveAlias(sql, 'emp', at(sql, 'emp.id'))!.target.text).toBe('emp');
    expect(resolveAlias(sql, 'D', 0)!.target.parts).toEqual(['Dept']);
    expect(resolveAlias(sql, 'x', 0)!.target.text).toBe('scott.bonus');
    expect(findAliases(sql).map((d) => d.alias)).toEqual(['emp', 'D', 'x']);
  });

  it('CTE names lead to the CTE definition', () => {
    const sql = 'WITH top AS (SELECT * FROM emp), b(x) AS (SELECT 1 FROM dual) SELECT t.* FROM top t JOIN b ON 1=1';
    const t = resolveAlias(sql, 't', at(sql, 't.*'))!;
    expect(t.cte).toBe(true);
    expect(t.alias).toBe('top');
    expect(t.target.text).toBe('(SELECT * FROM emp)');
    expect(resolveAlias(sql, 'b', at(sql, 'JOIN b'))!.target.text).toBe('(SELECT 1 FROM dual)');
  });

  it('each UNION branch has its own aliases', () => {
    const sql = 'select a.col1, a.col2\n  from tbl_a a\nunion all\nselect a.b_col1, a.b_col2\n  from tbl_b a order by 1';
    expect(resolveAlias(sql, 'a', at(sql, 'a.col1'))!.target.text).toBe('tbl_a');
    expect(resolveAlias(sql, 'a', at(sql, 'a.b_col1'))!.target.text).toBe('tbl_b');
    // 괄호 안의 UNION 도 가지별로, 바깥 별칭은 그대로
    const sub = 'SELECT x.k FROM (SELECT a.c FROM t1 a MINUS SELECT a.d FROM t2 a) x';
    expect(resolveAlias(sub, 'a', at(sub, 'a.c'))!.target.text).toBe('t1');
    expect(resolveAlias(sub, 'a', at(sub, 'a.d'))!.target.text).toBe('t2');
    expect(resolveAlias(sub, 'x', at(sub, 'x.k'))!.target.kind).toBe('subquery');
    // CTE 는 모든 가지에서 보인다
    const cte = 'WITH w AS (SELECT 1 c FROM dual) SELECT w.c FROM w UNION SELECT v.c FROM w v';
    expect(resolveAlias(cte, 'v', at(cte, 'v.c'))!.cte).toBe(true);
  });

  it('UPDATE / DELETE / INSERT / MERGE targets and keywords are not aliases', () => {
    expect(resolveAlias('UPDATE emp e SET e.x = 1', 'e', 20)!.target.text).toBe('emp');
    expect(resolveAlias('DELETE FROM emp WHERE emp.id = 1', 'emp', 25)!.target.text).toBe('emp');
    const m = 'MERGE INTO emp t USING (SELECT 1 id FROM dual) s ON (t.id = s.id) WHEN MATCHED THEN UPDATE SET t.x = 1';
    expect(resolveAlias(m, 's', at(m, 's.id'))!.target.kind).toBe('subquery');
    expect(resolveAlias(m, 't', at(m, 't.id'))!.target.text).toBe('emp');
    const j = 'SELECT * FROM a LEFT JOIN b ON a.id = b.id WHERE a.x = 1 ORDER BY a.id';
    expect(findAliases(j).map((d) => d.alias)).toEqual(['a', 'b']);
  });

  it('ignores strings and comments', () => {
    const sql = "SELECT 'FROM x y' AS s -- FROM z w\nFROM real r /* JOIN q p */";
    expect(findAliases(sql).map((d) => d.alias)).toEqual(['r']);
  });
});

describe('nameAt', () => {
  it('returns the name, its qualifier and whether a dot follows', () => {
    const sql = 'SELECT e.name FROM hr.emp e';
    expect(nameAt(sql, at(sql, 'name'))).toMatchObject({ name: 'name', qualifier: 'e', followedByDot: false });
    expect(nameAt(sql, at(sql, 'e.name'))).toMatchObject({ name: 'e', followedByDot: true });
    expect(nameAt(sql, at(sql, 'emp'))).toMatchObject({ name: 'emp', qualifier: 'hr' });
    expect(nameAt('SELECT  1', 7)).toBeNull();
  });
});

describe('tableRefAt', () => {
  it('returns the table name under the offset, not aliases or CTE names', () => {
    const sql = 'WITH c AS (SELECT 1 FROM dual) SELECT e.id FROM hr.emp e JOIN dept ON dept.id = e.dept_id JOIN c ON 1 = 1';
    expect(tableRefAt(sql, at(sql, 'emp e'))).toMatchObject({ parts: ['hr', 'emp'] });
    expect(tableRefAt(sql, at(sql, 'hr.emp'))).toMatchObject({ parts: ['hr', 'emp'] });
    expect(tableRefAt(sql, at(sql, 'dept ON'))).toMatchObject({ parts: ['dept'] });
    // 별칭 선언과 별칭 사용, 컬럼, CTE 이름은 아니다
    expect(tableRefAt(sql, at(sql, 'e JOIN'))).toBeNull();
    expect(tableRefAt(sql, at(sql, 'e.id'))).toBeNull();
    expect(tableRefAt(sql, at(sql, 'dept.id') + 5)).toBeNull();
    expect(tableRefAt(sql, at(sql, 'c ON'))).toBeNull();
    expect(tableRefAt('UPDATE "Emp" SET x = 1', 8)).toMatchObject({ parts: ['Emp'] });
  });
});
