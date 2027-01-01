import { ConnectionProfile, DatabaseKind, TxMode } from '../types';
import type { TabState } from '../tabs/tabs';

export const DEFAULT_SQL = '-- Query Console\n';

export const firstLine = (sql: string) => {
  // 렌더마다 모든 탭에 대해 부르므로 문서 전체를 나누지 않고 앞에서부터 필요한 줄까지만 본다
  let first = '';
  for (let from = 0; from <= sql.length; ) {
    const nl = sql.indexOf('\n', from);
    const end = nl === -1 ? sql.length : nl;
    const line = sql.slice(from, end).trim();
    if (line && !line.startsWith('--')) return line.slice(0, 80);
    first ||= line;
    from = end + 1;
  }
  return first.slice(0, 80);
};

export type RunMode = 'statement' | 'script' | 'explain';

/** DB별 Explain 접두사 (미지원이면 null) */
/** Explain: 선행 문장(같은 세션에서 먼저 실행)과 결과를 읽는 본 쿼리. 미지원 DB 는 null */
export const explainPlan = (kind: DatabaseKind, text: string): { pre: string[]; main: string } | null => {
  switch (kind) {
    case 'sqlite': return { pre: [], main: `EXPLAIN QUERY PLAN ${text}` };
    case 'postgres':
    case 'mysql': return { pre: [], main: `EXPLAIN ${text}` };
    // Oracle: 계획을 PLAN_TABLE(세션 전용)에 저장한 뒤 같은 세션에서 DBMS_XPLAN 으로 읽는다
    case 'oracle':
      return { pre: [`EXPLAIN PLAN FOR ${text}`], main: 'SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY())' };
    default: return null;
  }
};

/** DB 별 "상위 N행" 조회 문법 */
export const topRowsQuery = (kind: DatabaseKind, table: string, n = 100): string =>
  kind === 'oracle'
    ? `SELECT * FROM ${table} FETCH FIRST ${n} ROWS ONLY`
    : kind === 'mssql'
    ? `SELECT TOP ${n} * FROM ${table}`
    : `SELECT * FROM ${table} LIMIT ${n}`;

/** 새 세션의 기본 스키마를 묻는 쿼리 (SQLite 는 항상 main 이라 조회하지 않음) */
export const currentSchemaQuery = (kind: DatabaseKind): string | null => {
  switch (kind) {
    case 'postgres': return 'SELECT current_schema()';
    case 'mysql': return 'SELECT DATABASE()';
    case 'mssql': return 'SELECT SCHEMA_NAME()';
    case 'oracle': return "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL";
    default: return null;
  }
};

export const preview = (sql: string) => (sql.length > 400 ? sql.slice(0, 400) + '…' : sql);

/** 접속의 환경 이름 (확인 문구용) */
export const envNameOf = (c: ConnectionProfile): string =>
  typeof c.environment.level === 'string' ? c.environment.level : c.environment.level.custom;

/** 탭의 트랜잭션 모드: 탭에서 고른 값, 없으면 접속의 기본값. 커밋하지 않은 변경이 남아 있으면 항상 수동 */
// 멀티 DB 탭은 접속 기본값을 따르지 않고 탭 설정만 본다 (기본 자동 커밋)
export const txModeOf = (tab: TabState, conn: ConnectionProfile | null): TxMode =>
  tab.txPending ? 'manual' : tab.txMode ?? (tab.kind !== 'multi' && conn?.manual_commit ? 'manual' : 'auto');

/** 에디터 입력이 멈춘 뒤 렌더용 sql 상태에 반영하기까지의 지연 (ms) */
export const SQL_COMMIT_DELAY = 300;
/** 큰 문서(LARGE_SQL 초과)의 반영 지연: 전체 텍스트를 만드는 횟수를 줄인다 */
export const LARGE_SQL_COMMIT_DELAY = 1500;
/** 키 컬럼이 없을 때 넘기는 고정 배열 (매 렌더 새 배열이면 memo 된 그리드가 다시 그려진다) */
export const NO_KEYS: string[] = [];

/** 확인 창에 보여 줄 대상 환경 (이름 + 환경 색) */
export const envBadgeOf = (c: ConnectionProfile): { label: string; color: string } => ({
  label: `${c.name} · ${envNameOf(c)}`,
  color: c.environment.primary_color,
});

/** 탭에 보이는 이름. 테이블 정의 탭은 SQL 이 없어 .sql 을 붙이지 않는다 */
export const tabLabel = (name: string, table = false): string => (table ? name : `${name}.sql`);
export const tabLabelOf = (tab: Pick<TabState, 'name' | 'kind'>): string => tabLabel(tab.name, tab.kind === 'table');
