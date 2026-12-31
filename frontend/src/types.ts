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
  /** 비밀번호(SQLite 는 암호화 키)를 OS 자격 증명 저장소에 저장하는 접속 (없으면 true) */
  save_password?: boolean;
  /** 비밀번호를 저장하지 않는 접속인데 이번 실행에서 아직 입력받지 않음: 접속 전에 입력 창을 띄운다 */
  login_required?: boolean;
  /** 저장된 비밀번호(키)가 있음: 데스크톱 앱에서 계정 확인 뒤 볼 수 있다 */
  has_password?: boolean;
  /** 소속 그룹 (없으면 미분류) */
  group?: string | null;
  /** 공용 캐시 이름 (없으면 이 접속 전용 로컬 캐시) */
  shared_cache?: string | null;
  /** 커넥션 풀 최대 연결 수 (없으면 기본 5) */
  pool_max?: number | null;
  /** 커넥션 풀 유휴 연결 유지 시간(초) (없으면 기본 600) */
  pool_idle_secs?: number | null;
  /** 기본 트랜잭션 모드: true 면 수동 커밋 (없으면 자동 커밋) */
  manual_commit?: boolean;
  /** SQL Server: SELECT 의 테이블에 WITH (NOLOCK) 이 없으면 에디터에 경고 */
  warn_nolock?: boolean;
}

/** 콘솔 탭의 트랜잭션 모드 */
export type TxMode = 'auto' | 'manual';

export interface ColumnMeta {
  name: string;
  data_type: string | Record<string, any>;
  raw_type_name: string;
  is_nullable: boolean;
  is_primary_key: boolean;
  comment?: string;
}

export interface DataValue {
  type: 'Null' | 'Bool' | 'Int' | 'UInt' | 'Float' | 'Text' | 'Json' | 'DateTime' | 'Bytes';
  /** Float 의 무한대와 NaN 은 JSON 숫자로 옮길 수 없어 글자다 ('Infinity', '-Infinity', 'NaN'). SQLite 의 결과와 입력에만 쓴다 */
  value?: any;
  /** JS 숫자로 옮기면 값이 바뀌는 숫자의 원래 표기 (JSON 이면 전체 본문). 있으면 value 는 반올림한 값이다 (utils/losslessJson.ts) */
  exact?: string;
}

export interface RowData {
  values: DataValue[];
}

export interface QueryResult {
  columns: ColumnMeta[];
  rows: RowData[];
  total_rows: number;
  affected_rows: number;
  /** 전체 실행 시간 (연결 확보 + 실행 + 첫 결과 가져오기) */
  execution_time_ms: number;
  /** 순수 쿼리 수행 시간 (DB 동작 시간: 본 문장 실행 + 결과 가져오기) */
  db_time_ms?: number;
  /** 연결을 얻는 데 걸린 시간 (커넥션 풀 재사용 시 거의 0) */
  connect_time_ms?: number;
  /** 실행 계획(Explain) 결과: 그리드가 컬럼 너비를 내용에 맞추고 앞 공백(들여쓰기)을 그대로 보여 준다 (화면에서만 붙인다) */
  explain?: boolean;
}

/** 커넥션 풀 상태 (접속 하나) */
export interface PoolStatus {
  max_size: number;
  in_use: number;
  idle: number;
  /** 열린 커서(가져오는 중인 결과)가 쥐고 있는 연결 */
  fetching?: number;
  /** 최대 연결 수 밖에서 연 임시 연결 (in_use/fetching 에 포함. 이전 서버 응답에는 없음) */
  extra?: number;
  opened: number;
  reused: number;
  idle_timeout_secs: number;
  /** 이 접속에 열려 있는 수동 커밋 세션 수 (이전 서버 응답에는 없음) */
  sessions?: number;
  /** 접속 중인지: 접속 끊기 전까지 true (쉬는 동안 연결이 0개여도 유지). 이전 서버 응답에는 없음 */
  connected?: boolean;
}

/** 현재 접속의 연결 상태 (인디케이터) */
export type ConnState = 'none' | 'connecting' | 'connected' | 'disconnected' | 'error';

/** 풀과 수동 커밋 세션을 합친, 실제로 열려 있는 DB 연결 수 */
export const openConnectionsOf = (p: PoolStatus): number => p.in_use + p.idle + (p.fetching ?? 0) + (p.sessions ?? 0);

/** 순수 쿼리 수행 시간 (서버가 주지 않은 이전 응답이면 전체 시간) */
export const dbTimeOf = (r: QueryResult): number => r.db_time_ms ?? r.execution_time_ms;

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
  /** 수동 커밋 세션에서 실행했을 때: 커밋/롤백하지 않은 변경이 있는지 */
  tx_pending?: boolean;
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
  /** 이 결과를 낸 문장 (스크립트면 마지막으로 실행한 문장) */
  sql?: string;
  /** 서버에 더 가져올 행이 남아 있다 */
  truncated?: boolean;
}

/** 멀티 DB 결과 보기: 한 그리드로 합쳐 보기(merged) / DB 별 탭(split) / 기준 DB 와의 차이(diff) */
export type MultiView = 'merged' | 'split' | 'diff';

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
  kind: 'query' | 'apply' | 'error' | 'fetch' | 'cancel';
  sql: string;
  ms?: number;
  rows?: number;
  affected?: number;
  /** fetch 로그: 추가로 불러온 행 수(rows)와 현재까지 로드된 총 행 수 */
  total?: number;
  /** 오류 내용. cancel 로그: 취소한 실행이 어떻게 끝났는지 */
  error?: string;
  /** cancel 로그: 취소되지 않은 것이 있어 확인이 필요하다 */
  warn?: boolean;
  /** apply 로그: 수동 커밋 세션에 반영됐지만 아직 커밋하지 않음 */
  uncommitted?: boolean;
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
