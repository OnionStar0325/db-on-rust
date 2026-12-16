import { describe, expect, it } from 'vitest';
import { cursorObjectAt, cursorObjectKey } from './cursorObject';

const at = (sql: string, word: string, nth = 0) => {
  let i = -1;
  for (let k = 0; k <= nth; k++) i = sql.indexOf(word, i + 1);
  return cursorObjectAt(sql, i + 1, new Set(['SELECT', 'FROM', 'WHERE', 'COUNT', 'AND']));
};

describe('cursorObjectAt', () => {
  it('table name with and without schema', () => {
    expect(at('SELECT * FROM hr.emp e', 'emp')).toEqual({ type: 'table', schema: 'hr', name: 'emp' });
    expect(at('SELECT * FROM emp', 'emp')).toEqual({ type: 'table', schema: null, name: 'emp' });
  });

  it('alias resolves to its table', () => {
    expect(at('SELECT e.ename FROM hr.emp e', 'e.')).toEqual({ type: 'table', schema: 'hr', name: 'emp' });
  });

  it('qualified column uses the alias table', () => {
    expect(at('SELECT e.ename FROM hr.emp e', 'ename')).toEqual({ type: 'column', column: 'ename', tables: [{ schema: 'hr', name: 'emp' }] });
  });

  it('unqualified column lists the tables of the statement', () => {
    const o = at('SELECT ename FROM emp e JOIN dept d ON e.deptno = d.deptno', 'ename');
    expect(o).toEqual({ type: 'column', column: 'ename', tables: [{ schema: null, name: 'emp' }, { schema: null, name: 'dept' }] });
  });

  it('routine call', () => {
    expect(at('SELECT hr.get_sal(1) FROM dual', 'get_sal')).toEqual({ type: 'routine', schema: 'hr', name: 'get_sal' });
    expect(at('EXEC dbo.proc1 @a = 1', 'proc1')).toEqual({ type: 'routine', schema: 'dbo', name: 'proc1' });
  });

  it('keywords and built-ins are not objects', () => {
    expect(at('SELECT COUNT(*) FROM emp', 'COUNT')).toBeNull();
    expect(at('SELECT 1 FROM emp', 'SELECT')).toBeNull();
  });

  it('key is stable per object', () => {
    expect(cursorObjectKey(at('SELECT * FROM emp', 'emp'))).toBe(cursorObjectKey(at('SELECT * FROM emp WHERE 1=1', 'emp')));
    expect(cursorObjectKey(null)).toBe('');
  });
});
