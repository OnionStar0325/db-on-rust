import { describe, expect, it } from 'vitest';
import { nameOccurrences, nextOccurrence } from './sqlOccurrences';

/** 첫 번째(n 번째) needle 을 선택했을 때 찾은 위치의 원문과 앞 글자 */
const pick = (sql: string, needle: string, nth = 0) => {
  let at = -1;
  for (let i = 0; i <= nth; i++) at = sql.indexOf(needle, at + 1);
  const found = nameOccurrences(sql, at, at + needle.length);
  return found?.map((o) => `${sql.slice(Math.max(0, o.start - 2), o.start)}|${sql.slice(o.start, o.end)}`) ?? null;
};

describe('nameOccurrences', () => {
  const sql = 'SELECT A.DEPT_ID, A.NAME, B.DEPT_ID AS A FROM EMP A JOIN DEPT B ON A.DEPT_ID = B.DEPT_ID WHERE A.NAME <> \'A\'';

  it('alias selection highlights only alias definitions and A. qualifiers', () => {
    const r = pick(sql, 'A.', 0)!; // A.DEPT_ID 의 A 선택
    // 실제로 A 한 글자 선택
    const at = sql.indexOf('A.DEPT_ID');
    const found = nameOccurrences(sql, at, at + 1)!;
    expect(found.map((o) => sql.slice(o.start, o.end + 1))).toEqual(['A.', 'A.', 'A ', 'A.', 'A.']);
    // 컬럼 별칭 `AS A` 와 문자열 'A' 는 제외
    expect(found.some((o) => sql.slice(o.start - 3, o.start) === 'AS ')).toBe(false);
    expect(r).toBeNull(); // 'A.' 두 글자는 이름 하나가 아니다
  });

  it('column selection highlights the same name with any qualifier', () => {
    const r = pick(sql, 'DEPT_ID')!;
    expect(r).toEqual(['A.|DEPT_ID', 'B.|DEPT_ID', 'A.|DEPT_ID', 'B.|DEPT_ID']);
  });

  it('does not match a longer name or strings and comments', () => {
    const s = "SELECT ID, ID2, 'ID' FROM T -- ID\nWHERE id = 1";
    expect(pick(s, 'ID')).toEqual(['T |ID', 'E |id']);
  });

  it('table without an alias acts as its own alias', () => {
    const s = 'SELECT EMP.ID, X.EMP FROM HR.EMP JOIN X ON X.EMP = EMP.ID';
    const at = s.indexOf('EMP.ID');
    const found = nameOccurrences(s, at, at + 3)!.map((o) => s.slice(o.start - 3, o.end + 1));
    // EMP. 한정자와 FROM HR.EMP 의 EMP 만 (X.EMP 컬럼은 제외)
    expect(found).toEqual(['CT EMP.', 'HR.EMP ', ' = EMP.']);
  });

  it('stays inside the statement at the selection', () => {
    const s = 'SELECT ID FROM A;\nSELECT ID FROM B';
    const at = s.lastIndexOf('ID');
    expect(nameOccurrences(s, at, at + 2, { splitOn: ';' } as never)!.every((o) => o.start > s.indexOf(';'))).toBe(true);
  });

  it('partial or multi-word selections fall back (null)', () => {
    expect(pick(sql, 'DEPT')).toBeNull();
    expect(pick(sql, 'A.DEPT_ID')).toBeNull();
  });
});

describe('nextOccurrence', () => {
  const all = [{ start: 1, end: 2 }, { start: 5, end: 6 }, { start: 9, end: 10 }];
  it('takes the next one after the last chosen and wraps around', () => {
    expect(nextOccurrence(all, [{ start: 5, end: 6 }])).toEqual({ start: 9, end: 10 });
    expect(nextOccurrence(all, [{ start: 5, end: 6 }, { start: 9, end: 10 }])).toEqual({ start: 1, end: 2 });
    expect(nextOccurrence(all, all)).toBeNull();
  });
});
