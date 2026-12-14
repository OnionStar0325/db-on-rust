import { describe, expect, it } from 'vitest';
import { findAliases, nameAt, resolveAlias, routineRefAt, tableRefAt } from './sqlAliases';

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

  it('inline views after CROSS / OUTER APPLY', () => {
    const sql =
      'SELECT e.id, v.cnt, w.x FROM emp e OUTER APPLY (SELECT COUNT(*) cnt FROM dept d WHERE d.id = e.dept_id) v ' +
      'CROSS APPLY (SELECT 1 x UNION ALL SELECT 2 FROM dual) AS w, bonus b WHERE v.cnt > 0 AND b.id = e.id';
    const v = resolveAlias(sql, 'v', at(sql, 'v.cnt'))!;
    expect(v.target.kind).toBe('subquery');
    expect(v.target.text).toBe('(SELECT COUNT(*) cnt FROM dept d WHERE d.id = e.dept_id)');
    expect(sql.slice(v.aliasStart, v.aliasEnd)).toBe('v');
    expect(resolveAlias(sql, 'v', at(sql, 'v.cnt >'))!.aliasStart).toBe(v.aliasStart);
    expect(resolveAlias(sql, 'w', at(sql, 'w.x'))!.target.text).toBe('(SELECT 1 x UNION ALL SELECT 2 FROM dual)');
    // 안쪽 FROM 의 별칭과 APPLY 뒤 쉼표 항목
    expect(resolveAlias(sql, 'd', at(sql, 'd.id'))!.target.text).toBe('dept');
    expect(resolveAlias(sql, 'b', at(sql, 'b.id'))!.target.text).toBe('bonus');
    expect(resolveAlias(sql, 'e', at(sql, 'e.dept_id'))!.target.text).toBe('emp');
  });

  it('same alias inside an APPLY view, on the APPLY view and on an outer table', () => {
    const v = (sql: string, marker: string, nth: number) => resolveAlias(sql, 'v', at(sql, marker, nth))?.target.text;
    const view = '(SELECT COUNT(*) cnt, v.id FROM dept v WHERE v.id = e.dept_id GROUP BY v.id)';
    const sql = `SELECT v.cnt, e.id FROM emp e OUTER APPLY ${view} v WHERE v.cnt > 0 ORDER BY v.id`;
    expect([0, 1, 2].map((n) => v(sql, 'v.id', n))).toEqual(['dept', 'dept', 'dept']);
    expect([v(sql, 'v.cnt', 0), v(sql, 'v.cnt', 1), v(sql, 'v.id', 3)]).toEqual([view, view, view]);
    // APPLY 안 UNION 가지마다 v
    const u = '(SELECT v.a FROM t1 v WHERE v.a = e.id UNION ALL SELECT v.b FROM t2 v WHERE v.b = e.id)';
    const sql2 = `SELECT v.a FROM emp e CROSS APPLY ${u} v WHERE v.a > 0`;
    expect([v(sql2, 'v.a', 0), v(sql2, 'v.a', 1), v(sql2, 'v.b', 1), v(sql2, 'v.a', 3)]).toEqual([u, 't1', 't2', u]);
    // 바깥 테이블 v, APPLY 안의 v, 그 안 APPLY 의 v
    const inner = '(SELECT v.z FROM t3 v WHERE v.z = 1)';
    const mid = `(SELECT v.y, w.z FROM t2 v OUTER APPLY ${inner} w WHERE v.y = 2)`;
    const sql3 = `SELECT v.x, q.y FROM t1 v CROSS APPLY ${mid} q WHERE v.x = q.y`;
    expect([v(sql3, 'v.x', 0), v(sql3, 'v.y', 0), v(sql3, 'v.z', 1), v(sql3, 'v.y', 1), v(sql3, 'v.x', 1)]).toEqual(['t1', 't2', 't3', 't2', 't1']);
    expect(resolveAlias(sql3, 'w', at(sql3, 'w.z'))?.target.text).toBe(inner);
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

describe('routineRefAt', () => {
  const builtins = new Set(['COUNT', 'IN', 'EXISTS', 'VALUES', 'TABLE', 'NVL']);
  it('returns function and procedure calls, with the schema', () => {
    const sql = 'SELECT hr.get_sal(e.id), COUNT(*), NVL(e.x, 0) FROM emp e WHERE e.id IN (1) AND f2 (1) > 0';
    expect(routineRefAt(sql, at(sql, 'get_sal'), builtins)).toMatchObject({ parts: ['hr', 'get_sal'] });
    expect(routineRefAt(sql, at(sql, 'hr.get'), builtins)).toMatchObject({ parts: ['hr', 'get_sal'] });
    expect(routineRefAt(sql, at(sql, 'f2'), builtins)).toMatchObject({ parts: ['f2'] });
    // 내장 함수, 키워드, 컬럼, 테이블, 별칭은 아니다
    expect(routineRefAt(sql, at(sql, 'COUNT'), builtins)).toBeNull();
    expect(routineRefAt(sql, at(sql, 'NVL'), builtins)).toBeNull();
    expect(routineRefAt(sql, at(sql, 'IN ('), builtins)).toBeNull();
    expect(routineRefAt(sql, at(sql, 'e.id'), builtins)).toBeNull();
    expect(routineRefAt(sql, at(sql, 'emp'), builtins)).toBeNull();
  });
  it('EXEC / CALL without parentheses, table functions', () => {
    expect(routineRefAt('EXEC dbo.usp_load @a = 1', 6)).toMatchObject({ parts: ['dbo', 'usp_load'] });
    expect(routineRefAt('exec p_job;', 6)).toMatchObject({ parts: ['p_job'] });
    expect(routineRefAt('CALL [my proc](1)', 6)).toMatchObject({ parts: ['my proc'] });
    const tf = 'SELECT * FROM TABLE(pkg_f(1)) t, my_tf(2) x';
    expect(routineRefAt(tf, at(tf, 'pkg_f'), builtins)).toMatchObject({ parts: ['pkg_f'] });
    expect(routineRefAt(tf, at(tf, 'my_tf'), builtins)).toMatchObject({ parts: ['my_tf'] });
    expect(routineRefAt(tf, at(tf, 'TABLE'), builtins)).toBeNull();
  });
  it('column lists after table names and CTE names are not calls', () => {
    for (const [sql, m] of [
      ['INSERT INTO t (a) VALUES (1)', 't ('],
      ['CREATE TABLE t2 (id INT)', 't2'],
      ['ALTER TABLE x ADD FOREIGN KEY (a) REFERENCES dept (id)', 'dept'],
      ['WITH c (a) AS (SELECT 1 FROM dual) SELECT * FROM c', 'c ('],
      ['SELECT a FROM t', 'a'],
    ]) {
      expect(routineRefAt(sql, at(sql, m), builtins), sql).toBeNull();
    }
  });
});
