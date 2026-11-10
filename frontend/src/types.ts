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
}

/** 결과 그리드 편집 컨텍스트 (단일 테이블 SELECT 일 때만 table 존재) */
export interface GridContext {
  table: string | null;
  schema: string | null;
  primary_keys: string[];
}

export interface ConsoleEntry {
  id: number;
  time: string;
  kind: 'query' | 'apply' | 'error';
  sql: string;
  ms?: number;
  rows?: number;
  affected?: number;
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
