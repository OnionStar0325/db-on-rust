import { findAliases, nameAt, resolveAlias, routineRefAt, tableRefAt, tokenize } from './sqlAliases';
import { plainQQuotes } from './qQuote';
import { isDatepart } from './sqlDateparts';
import type { SplitOptions } from './sqlStatements';

/**
 * 에디터 커서가 가리키는 DB 오브젝트 (사이드바 트리 동기화용).
 *  - table: 테이블·뷰 이름 위. column 이 있으면 그 테이블의 컬럼 위
 *  - routine: 프로시저/함수 호출 이름 위
 * 한정자 없는 컬럼은 문장의 테이블이 여럿일 수 있어 후보 테이블 목록(tables)으로 준다
 */
export type CursorObject =
  | { type: 'table'; schema: string | null; name: string }
  | { type: 'column'; column: string; tables: { schema: string | null; name: string }[] }
  | { type: 'routine'; schema: string | null; name: string };

const refOf = (parts: string[]) => ({ schema: parts.length > 1 ? parts[parts.length - 2] : null, name: parts[parts.length - 1] });

/** start 에서 시작하는 이름이 날짜 부분인지 (SQL Server, MySQL, Oracle) */
export const isDatepartAt = (sql: string, start: number, opts: SplitOptions): boolean => {
  const tokens = tokenize(opts.plsql ? plainQQuotes(sql) : sql);
  return isDatepart(tokens, tokens.findIndex((t) => t.start === start), opts);
};

/** 같은 오브젝트인지 (커서가 움직여도 같은 오브젝트면 트리를 다시 맞추지 않는다) */
export const cursorObjectKey = (o: CursorObject | null): string =>
  !o ? '' : o.type === 'column' ? `column|${o.column}|${o.tables.map((t) => `${t.schema ?? ''}.${t.name}`).join(',')}` : `${o.type}|${o.schema ?? ''}|${o.name}`;

/**
 * text 의 offset 위치 오브젝트. exclude 는 키워드·내장 함수 (대문자): 따옴표 없는 한 단어가 여기에 있으면 오브젝트가 아니다.
 * opts 가 SQL Server, MySQL, Oracle 이면 날짜 부분(`DATEADD(day, ...)`, `INTERVAL 1 DAY` 의 day)도 오브젝트가 아니다
 */
export const cursorObjectAt = (text: string, offset: number, exclude: ReadonlySet<string> = new Set(), opts: SplitOptions = {}): CursorObject | null => {
  const sql = opts.plsql ? plainQQuotes(text) : text;
  const n = nameAt(sql, offset);
  if (n && isDatepartAt(sql, n.start, opts)) return null;
  const defs = findAliases(sql);
  const table = tableRefAt(sql, offset, defs);
  if (table) return { type: 'table', ...refOf(table.parts) };
  const routine = routineRefAt(sql, offset, exclude, defs);
  if (routine) return { type: 'routine', ...refOf(routine.parts) };
  if (!n) return null;
  const tableOf = (alias: string) => {
    const def = resolveAlias(sql, alias, offset, defs);
    return def && def.target.kind === 'table' && def.target.parts ? refOf(def.target.parts) : null;
  };
  // 별칭(`e.` 의 e 또는 별칭 선언) 위: 그 별칭의 테이블
  if (n.followedByDot || defs.some((d) => d.aliasStart === n.start)) {
    if (n.qualifier) return null; // `HR.EMP.` 처럼 스키마.테이블 뒤의 점
    const t = tableOf(n.name);
    return t ? { type: 'table', ...t } : null;
  }
  // `e.name`: e 가 가리키는 테이블의 컬럼 (별칭이 아니면 테이블 이름으로 본다)
  if (n.qualifier) {
    const t = tableOf(n.qualifier) ?? { schema: null, name: n.qualifier };
    return { type: 'column', column: n.name, tables: [t] };
  }
  if (exclude.has(n.name.toUpperCase())) return null;
  // 한정자 없는 이름: 문장 안(커서를 감싸는 범위)의 테이블들의 컬럼 후보
  const tables = defs
    .filter((d) => !d.cte && d.target.kind === 'table' && d.target.parts && offset >= d.scopeStart && offset <= d.scopeEnd)
    .map((d) => refOf(d.target.parts!));
  return tables.length ? { type: 'column', column: n.name, tables } : null;
};
