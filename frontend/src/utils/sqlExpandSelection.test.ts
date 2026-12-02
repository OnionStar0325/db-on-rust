import { describe, expect, it } from 'vitest';
import { expandSelection } from './sqlExpandSelection';

/** `|` 위치(선택 없음)에서 시작해 끝까지 넓힌 단계들의 텍스트 */
const steps = (withCursor: string, max = 12): string[] => {
  const at = withCursor.indexOf('|');
  const sql = withCursor.replace('|', '');
  let sel = { start: at, end: at };
  const out: string[] = [];
  for (let i = 0; i < max; i++) {
    const next = expandSelection(sql, sel);
    if (!next) break;
    out.push(sql.slice(next.start, next.end));
    sel = next;
  }
  return out;
};

describe('expandSelection', () => {
  it('word, qualified name, condition, clause, statement, document', () => {
    const doc = 'SELECT 1 FROM dual;\nSELECT a.id, b.name FROM emp a JOIN dept b ON b.id = a.dept_id WHERE a.sal > 10 AND b.na|me = \'X\'';
    expect(steps(doc)).toEqual([
      'name',
      'b.name',
      "b.name = 'X'",
      "a.sal > 10 AND b.name = 'X'",
      "WHERE a.sal > 10 AND b.name = 'X'",
      "SELECT a.id, b.name FROM emp a JOIN dept b ON b.id = a.dept_id WHERE a.sal > 10 AND b.name = 'X'",
      doc.replace('|', ''),
    ]);
  });

  it('select list item and the whole list', () => {
    expect(steps('SELECT a, b + c| AS x, d FROM t').slice(0, 4)).toEqual(['c', 'b + c AS x', 'a, b + c AS x, d', 'SELECT a, b + c AS x, d']);
  });

  it('string contents, then the literal with quotes', () => {
    expect(steps("SELECT * FROM t WHERE x = 'ab|c'").slice(0, 3)).toEqual(['abc', "'abc'", "x = 'abc'"]);
  });

  it('parentheses: inside, then with the parentheses', () => {
    const r = steps('SELECT * FROM t WHERE id IN (SELECT id FROM u WHERE k| = 1)');
    expect(r.slice(0, 5)).toEqual(['k', 'k = 1', 'WHERE k = 1', 'SELECT id FROM u WHERE k = 1', '(SELECT id FROM u WHERE k = 1)']);
    expect(r[5]).toBe('id IN (SELECT id FROM u WHERE k = 1)');
  });

  it('BETWEEN ... AND stays one condition, JOIN modifiers start the clause', () => {
    expect(steps('SELECT * FROM t WHERE x BETWEEN 1 AND 2| AND y = 3').slice(0, 2)).toEqual(['2', 'x BETWEEN 1 AND 2']);
    expect(steps('SELECT * FROM a LEFT OUTER JOIN b| ON b.id = a.id').slice(0, 2)).toEqual(['b', 'LEFT OUTER JOIN b']);
  });

  it('nothing wider than the document', () => {
    expect(expandSelection('SELECT 1', { start: 0, end: 8 })).toBeNull();
  });
});
