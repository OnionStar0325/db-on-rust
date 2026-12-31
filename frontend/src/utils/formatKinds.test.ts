import { describe, expect, it } from 'vitest';
import { formatKindsOf } from './formatKinds';

const conn = (scheme: string) => ({ connection_url: `${scheme}://host/db` });
const [oracle, mysql, mssql, postgres] = ['oracle', 'mysql', 'mssql', 'postgres'].map(conn);

describe('formatKindsOf', () => {
  it('uses only the connection of the tab', () => {
    expect(formatKindsOf([oracle], [oracle, mysql])).toEqual({ kind: 'oracle', targets: ['oracle'] });
    expect(formatKindsOf([mysql], [oracle, mysql])).toEqual({ kind: 'mysql', targets: ['mysql'] });
  });

  it('sends every target of a multi-DB tab, with the grammar of the first one', () => {
    expect(formatKindsOf([postgres, mssql, postgres, mysql], [oracle])).toEqual({ kind: 'postgres', targets: ['postgres', 'mssql', 'mysql'] });
  });

  it('looks at the registered connections when the tab has none', () => {
    expect(formatKindsOf([], [oracle, mysql])).toEqual({ targets: ['oracle', 'mysql'] });
    expect(formatKindsOf([], [])).toEqual({ targets: [] });
  });
});
