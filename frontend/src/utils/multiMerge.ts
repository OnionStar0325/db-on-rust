import { ColumnMeta, DataValue, MultiDbRun, QueryResult, dbTimeOf } from '../types';
import { caseSensitiveNames, columnNameOf, matchColumnIds } from './multiDiff';

/**
 * 멀티 DB 결과를 한 그리드로 합친다: 맨 앞에 커넥션 이름 컬럼, 그 뒤로 대상들의 컬럼을 이름으로 맞춘다
 * (matchColumnIds: 대소문자는 caseSensitiveNames 의 이름만 구분하고, 한 결과에 같은 이름이 여러 번 나오면 순서대로 따로 둔다).
 * 없는 컬럼은 NULL. 실패한 대상은 빠진다.
 */
export const mergeMultiRun = (run: MultiDbRun, connColumn: string): QueryResult | null => {
  const ok = run.results.filter((r) => r.success && r.data);
  if (ok.length === 0) return null;
  const columns: ColumnMeta[] = [];
  const index = new Map<string, number>();
  const results = ok.map((r) => r.data!);
  const ids = matchColumnIds(results, caseSensitiveNames(results));
  const perResult = results.map((data, ri) => {
    const keys = ids[ri];
    keys.forEach((key, i) => {
      if (!index.has(key)) {
        index.set(key, columns.length);
        columns.push({ ...data.columns[i], name: columnNameOf(key, data.columns[i].name) });
      }
    });
    return keys.map((key) => index.get(key)!);
  });
  // 커넥션 컬럼 이름이 결과 컬럼과 겹치면 구분되게 바꾼다
  let name = connColumn;
  while (columns.some((c) => c.name === name)) name = `#${name}`;
  const connMeta: ColumnMeta = { name, data_type: 'Text', raw_type_name: 'TEXT', is_nullable: false, is_primary_key: false };
  const rows = ok.flatMap((r, ri) => {
    const pos = perResult[ri];
    return r.data!.rows.map((row) => {
      const values: DataValue[] = Array.from({ length: columns.length + 1 }, () => ({ type: 'Null' as const }));
      values[0] = { type: 'Text', value: r.connectionName };
      row.values.forEach((v, i) => {
        values[pos[i] + 1] = v;
      });
      return { values };
    });
  });
  return {
    columns: [connMeta, ...columns],
    rows,
    total_rows: rows.length,
    affected_rows: ok.reduce((n, r) => n + (r.data!.affected_rows ?? 0), 0),
    execution_time_ms: Math.max(...ok.map((r) => r.data!.execution_time_ms)),
    db_time_ms: Math.max(...ok.map((r) => dbTimeOf(r.data!))),
  };
};
