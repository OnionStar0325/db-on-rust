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
