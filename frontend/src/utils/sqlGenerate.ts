/**
 * 그리드 행으로 INSERT / UPDATE / MERGE 문을 만든다 (내보내기, 우클릭 메뉴 복사).
 *
 * - 값 리터럴은 IN 조건 값 복사와 같은 규칙(sqlInList.ts `sqlLiteral`)을 쓴다
 * - 식별자는 서버의 그리드 변경 SQL(crates/db-core/src/diff.rs `escape_identifier`)처럼 DB 별 따옴표로 감싼다
 * - UPDATE 와 MERGE 는 행을 찾을 키(PK) 컬럼이 필요하다. 키를 모르거나 결과에 없으면 만들지 않는다
 * - MERGE 는 행을 MERGE_BATCH(100)개씩 묶어 문장 하나로 만든다. DB 마다 문법이 다르다:
 *   Oracle `MERGE INTO … USING (SELECT … FROM DUAL)`, SQL Server `MERGE INTO … USING (VALUES …)`,
 *   PostgreSQL/SQLite `INSERT … ON CONFLICT … DO UPDATE`, MySQL `INSERT … ON DUPLICATE KEY UPDATE`
 */
import type { DatabaseKind, DataValue } from '../types';
import { sqlLiteral, type LiteralUse } from './sqlInList';

export type DmlKind = 'insert' | 'update' | 'merge';

/** MERGE(UPSERT) 문 하나에 넣는 최대 행 수 */
export const MERGE_BATCH = 100;

/** 테이블을 모를 때(조인·식 결과 등) INSERT 에 쓰는 자리표시 이름 */
export const PLACEHOLDER_TABLE = 'MY_TABLE';

export interface DmlTarget {
  kind: DatabaseKind;
  /** 테이블 이름. 없으면 PLACEHOLDER_TABLE */
  table: string | null;
  schema: string | null;
  /** 결과 컬럼 (값 배열과 같은 순서) */
  columns: { name: string; rawType?: string }[];
  /** 키 컬럼의 인덱스 (columns 기준). 비어 있으면 UPDATE/MERGE 를 만들 수 없다 */
  keyCols: number[];
}

export const quoteIdent = (name: string, kind: DatabaseKind): string => {
  switch (kind) {
    case 'mysql':
      return `\`${name.replace(/`/g, '``')}\``;
    case 'mssql':
      return `[${name.replace(/]/g, ']]')}]`;
    default:
      return `"${name.replace(/"/g, '""')}"`;
  }
};

const tableRef = (t: DmlTarget): string =>
  !t.table
    ? PLACEHOLDER_TABLE
    : t.schema
      ? `${quoteIdent(t.schema, t.kind)}.${quoteIdent(t.table, t.kind)}`
      : quoteIdent(t.table, t.kind);

/** 결과 컬럼 이름과 키 이름(대소문자 무시)으로 키 컬럼 인덱스를 찾는다. 키가 하나라도 결과에 없으면 빈 배열 */
export const keyColumnsOf = (columns: { name: string; is_primary_key?: boolean }[], primaryKeys: string[]): number[] => {
  if (primaryKeys.length > 0) {
    const idx = primaryKeys.map((pk) => columns.findIndex((c) => c.name.toLowerCase() === pk.toLowerCase()));
    return idx.some((i) => i < 0) ? [] : idx;
  }
  // 서버가 테이블 키를 알려 주지 않으면 드라이버가 표시한 키 컬럼을 쓴다
  return columns.map((c, i) => (c.is_primary_key ? i : -1)).filter((i) => i >= 0);
};

/** 이 종류의 문장을 만들 수 있는지. 만들 수 없으면 이유 키 (i18n) */
export const dmlUnavailable = (dml: DmlKind, t: DmlTarget, cols: number[]): 'noKey' | 'onlyKeys' | null => {
  if (dml === 'insert') return null;
  if (t.keyCols.length === 0) return 'noKey';
  if (dml === 'update' && !cols.some((c) => !t.keyCols.includes(c))) return 'onlyKeys';
  return null;
};

/**
 * rows: 행마다 전체 컬럼 값 (columns 와 같은 순서)
 * cols: 문장에 넣을 컬럼 인덱스 (UPDATE 의 SET, INSERT 의 컬럼). MERGE 는 키 컬럼을 자동으로 더한다
 * 만들 수 없는 종류면 빈 문자열
 */
export const generateDml = (dml: DmlKind, t: DmlTarget, rows: DataValue[][], cols: number[]): string => {
  if (dmlUnavailable(dml, t, cols) || rows.length === 0) return '';
  const q = (i: number) => quoteIdent(t.columns[i].name, t.kind);
  const lit = (row: DataValue[], i: number, use?: LiteralUse) => sqlLiteral(row[i] ?? { type: 'Null' }, t.kind, t.columns[i].rawType ?? '', use);
  const table = tableRef(t);
  const keyEq = (row: DataValue[], prefix = '') =>
    t.keyCols
      .map((k) => {
        const v = lit(row, k, 'key');
        return v === 'NULL' ? `${prefix}${q(k)} IS NULL` : `${prefix}${q(k)} = ${v}`;
      })
      .join(' AND ');

  if (dml === 'insert') {
    const names = cols.map(q).join(', ');
    return rows.map((r) => `INSERT INTO ${table} (${names}) VALUES (${cols.map((c) => lit(r, c)).join(', ')});`).join('\n');
  }

  if (dml === 'update') {
    const setCols = cols.filter((c) => !t.keyCols.includes(c));
    return rows
      .map((r) => `UPDATE ${table} SET ${setCols.map((c) => `${q(c)} = ${lit(r, c)}`).join(', ')} WHERE ${keyEq(r)};`)
      .join('\n');
  }

  // MERGE: 키 컬럼 + 고른 컬럼 (원래 컬럼 순서). 행을 MERGE_BATCH 개씩 묶어 문장 하나로 만든다
  const all = [...new Set([...t.keyCols, ...cols])].sort((a, b) => a - b);
  const setCols = all.filter((c) => !t.keyCols.includes(c));
  const names = all.map(q).join(', ');
  const on = t.keyCols.map((k) => `t.${q(k)} = s.${q(k)}`).join(' AND ');
  // MySQL, PostgreSQL, SQLite 는 INSERT 라서 값마다 컬럼 형식으로 바뀐다. 표로 묶이는 것은 MERGE 문의 원본뿐이다
  const use: LiteralUse = t.kind === 'oracle' || t.kind === 'mssql' ? 'rows' : 'value';
  const tuple = (r: DataValue[]) => `(${all.map((c) => lit(r, c, use)).join(', ')})`;
  const batches: DataValue[][][] = [];
  for (let i = 0; i < rows.length; i += MERGE_BATCH) batches.push(rows.slice(i, i + MERGE_BATCH));
  return batches
    .map((batch) => {
      // 여러 행이면 VALUES / UNION ALL 을 줄마다 나눠 읽기 쉽게 한다
      const sep = batch.length > 1 ? ',\n  ' : ', ';
      const values = batch.map(tuple).join(sep);
      switch (t.kind) {
        case 'oracle': {
          const src = batch.map((r) => `SELECT ${all.map((c) => `${lit(r, c, use)} AS ${q(c)}`).join(', ')} FROM DUAL`).join(batch.length > 1 ? '\n  UNION ALL ' : '');
          const upd = setCols.length ? ` WHEN MATCHED THEN UPDATE SET ${setCols.map((c) => `t.${q(c)} = s.${q(c)}`).join(', ')}` : '';
          return `MERGE INTO ${table} t USING (${src}) s ON (${on})${upd} WHEN NOT MATCHED THEN INSERT (${names}) VALUES (${all.map((c) => `s.${q(c)}`).join(', ')});`;
        }
        case 'postgres':
        case 'sqlite': {
          const keys = t.keyCols.map(q).join(', ');
          const act = setCols.length ? `DO UPDATE SET ${setCols.map((c) => `${q(c)} = EXCLUDED.${q(c)}`).join(', ')}` : 'DO NOTHING';
          return `INSERT INTO ${table} (${names}) VALUES ${values} ON CONFLICT (${keys}) ${act};`;
        }
        case 'mysql': {
          if (!setCols.length) return `INSERT IGNORE INTO ${table} (${names}) VALUES ${values};`;
          return `INSERT INTO ${table} (${names}) VALUES ${values} ON DUPLICATE KEY UPDATE ${setCols.map((c) => `${q(c)} = VALUES(${q(c)})`).join(', ')};`;
        }
        default: {
          // SQL Server 와 표준 MERGE (SQL:2003)
          const upd = setCols.length ? ` WHEN MATCHED THEN UPDATE SET ${setCols.map((c) => `${q(c)} = s.${q(c)}`).join(', ')}` : '';
          return `MERGE INTO ${table} AS t USING (VALUES ${values}) AS s (${names}) ON ${on}${upd} WHEN NOT MATCHED THEN INSERT (${names}) VALUES (${all.map((c) => `s.${q(c)}`).join(', ')});`;
        }
      }
    })
    .join('\n');
};
