export type DatabaseKind = 'postgres' | 'mysql' | 'mssql' | 'sqlite' | 'oracle' | 'custom';

export interface EnvironmentTheme {
  level: string | { custom: string };
  primary_color: string;
  background_tint: string;
  text_color: string;
  require_confirmation_for_dml: boolean;
}

export interface ConnectionProfile {
  id: string;
  name: string;
  environment: EnvironmentTheme;
  connection_url: string;
  read_only: boolean;
  /** 스키마 오브젝트를 캐싱할 대상 스키마 (비어 있으면 자동) */
  cache_schemas?: string[];
  /** 저장된 비밀번호를 OS 자격 증명 저장소에서 찾지 못해 비밀번호 없이 불러온 접속 */
  secret_missing?: boolean;
  /** 소속 그룹 (없으면 미분류) */
  group?: string | null;
  /** 공용 캐시 이름 (없으면 이 접속 전용 로컬 캐시) */
  shared_cache?: string | null;
}

export interface ColumnMeta {
  name: string;
  data_type: string | Record<string, any>;
  raw_type_name: string;
  is_nullable: boolean;
  is_primary_key: boolean;
  comment?: string;
}

export interface DataValue {
  type: 'Null' | 'Bool' | 'Int' | 'Float' | 'Text' | 'Json' | 'DateTime' | 'Bytes';
  value?: any;
}

export interface RowData {
  values: DataValue[];
}

export interface QueryResult {
  columns: ColumnMeta[];
  rows: RowData[];
  total_rows: number;
  affected_rows: number;
  execution_time_ms: number;
}

export interface OutcomeDto {
  target_id: string;
  success: boolean;
  data?: QueryResult;
  error?: string;
  /** 실제로 DB 에 전달된 SQL (변수 치환 후) */
  executed_sql?: string;
  /** 더 가져올 행이 남았을 때 서버 커서 ID */
  cursor_id?: string | null;
  has_more?: boolean;
}

/** 결과 그리드 편집 컨텍스트 (단일 테이블 SELECT 일 때만 table 존재) */
export interface GridContext {
  table: string | null;
  schema: string | null;
  primary_keys: string[];
}

/** 멀티 DB 실행에서 대상 DB 하나의 결과 */
export interface MultiDbResult {
  connectionId: string;
  connectionName: string;
  color: string;
  success: boolean;
  data: QueryResult | null;
  error: string | null;
}

/** 멀티 DB 실행 한 번의 결과 묶음 */
export interface MultiDbRun {
  sql: string;
  /** 실행 시각 (표시용) */
  time: string;
  results: MultiDbResult[];
}

export interface ConsoleEntry {
  id: number;
  time: string;
  kind: 'query' | 'apply' | 'error' | 'fetch';
  sql: string;
  ms?: number;
  rows?: number;
  affected?: number;
  /** fetch 로그: 추가로 불러온 행 수(rows)와 현재까지 로드된 총 행 수 */
  total?: number;
  error?: string;
}

export interface CellDiff {
  column_name: string;
  original_value: DataValue;
  new_value: DataValue;
}

export interface RowDiff {
  table_name: string;
  schema_name?: string;
  action: 'Update' | 'Insert' | 'Delete';
  primary_keys: Record<string, DataValue>;
  changed_cells: CellDiff[];
  insert_values: Record<string, DataValue>;
}

/** 레코드의 한 필드 (컬럼명 + 값) */
export interface RecordField {
  name: string;
  value: DataValue;
}

/** JSON View 에 표시할 선택 상태: 레코드 전체 + 클릭한 컬럼 */
export interface SelectedCell {
  colName: string;
  value: DataValue;
  record: RecordField[];
}
