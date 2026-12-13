import type { ConnectionProfile } from '../types';
import { postJson } from '../utils/api';
import { dbKindFromUrl } from '../utils/dbKind';

/** 서버 /api/schema/table-definition 응답 (crates/db-server/src/tabledef.rs) */
export interface DefColumn {
  position: string;
  name: string;
  data_type: string;
  nullable: boolean;
  default: string | null;
  pk: string | null;
  comment: string | null;
}

export interface DefConstraint {
  name: string;
  kind: string;
  columns: string[];
  ref_table: string | null;
  ref_columns: string[];
  on_delete: string | null;
  condition: string | null;
  status: string | null;
}

export interface DefIndex {
  name: string;
  unique: boolean;
  columns: string[];
  index_type: string | null;
  status: string | null;
}

export interface DefTrigger {
  name: string;
  timing: string;
  event: string;
  level: string;
  columns: string[];
  status: string | null;
  body: string | null;
}

export interface DefReference {
  name: string;
  table: string;
  columns: string[];
  ref_columns: string[];
  on_delete: string | null;
}

export interface TableDefinition {
  schema: string | null;
  name: string | null;
  object_type: string | null;
  via_synonym: string | null;
  info: [string, string][];
  columns: DefColumn[];
  constraints: DefConstraint[];
  indexes: DefIndex[];
  triggers: DefTrigger[];
  referenced_by: DefReference[];
  ddl: string | null;
  ddl_generated: boolean;
  /** DB 가 주는 DDL 을 쓰지 못한 까닭: no_privilege (Oracle 다른 소유자의 오브젝트) */
  ddl_note?: string | null;
  /** 항목별 오류 (info, columns, constraints, indexes, triggers, referenced_by, ddl) */
  errors: Record<string, string>;
  error: string | null;
}

/** 테이블 정의 탭 ID → 마지막으로 읽은 정의 (탭을 다시 볼 때 바로 보여 준다. 저장하지 않는다) */
const cache = new Map<string, TableDefinition>();
/** reload: 정의를 바꾼 것이 아니라 다시 읽어 달라는 요청 */
const listeners = new Set<(tabId: string, reload: boolean) => void>();

export const getTableDef = (tabId: string) => cache.get(tabId);

/** 탭의 정의를 바꾸고 그 탭을 보여 주는 화면에 알린다 */
export const putTableDef = (tabId: string, def: TableDefinition) => {
  cache.set(tabId, def);
  listeners.forEach((l) => l(tabId, false));
};

/** 탭을 보여 주는 화면에 다시 읽기를 요청한다 (이미 열린 테이블을 다시 열 때) */
export const reloadTableDef = (tabId: string) => listeners.forEach((l) => l(tabId, true));

export const dropTableDef = (tabId: string) => cache.delete(tabId);

export const onTableDef = (l: (tabId: string, reload: boolean) => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

export const fetchTableDefinition = async (conn: ConnectionProfile, schema: string | null, name: string): Promise<TableDefinition> => {
  const res = await postJson('/api/schema/table-definition', {
    kind: dbKindFromUrl(conn.connection_url),
    connection_url: conn.connection_url,
    connection_id: conn.id,
    schema,
    name,
  });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return (await res.json()) as TableDefinition;
};
