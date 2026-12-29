export interface LiveTemplate {
  id: string;
  /** 약어: 입력 후 Tab 으로 확장 */
  abbr: string;
  description: string;
  /** DataGrip 문법 ($VAR$, $END$, $SELECTION$) */
  text: string;
  enabled: boolean;
}

export interface ExecOptions {
  /** 운영(확인 필요 환경)에서 DML/DDL 실행 전 확인 */
  confirmDml: boolean;
  /** WHERE 없는 UPDATE/DELETE 경고 */
  warnNoWhere: boolean;
  /** 스크립트 실행 중 오류 시 중단 */
  scriptStopOnError: boolean;
  /** 한 번에 가져올 행 수 (커서 청크 크기). 0 이면 전체를 한 번에 */
  fetchSize: number;
  /** 결과 그리드에 보이는 청크 다음 청크를 미리 읽어 둔다 (미리 읽기 버퍼) */
  prefetch: boolean;
  /** 쿼리 실행 시간 제한(초). 넘으면 DB 쪽에서 문장을 멈춘다. 0 이면 제한 없음 */
  queryTimeoutSec: number;
  /** 그리드 적용: UPDATE/INSERT/DELETE 를 바인드 변수 방식(값과 PK 조건만 자리표시자)으로 실행해 같은 문장을 재사용 (없으면 false) */
  applyReuse?: boolean;
}

export type ActionId =
  | 'run'
  | 'runNewResult'
  | 'runScript'
  | 'explain'
  | 'cancel'
  | 'format'
  | 'duplicateLine'
  | 'deleteLine'
  | 'settings'
  | 'switchTab'
  | 'switchConnection'
  | 'queryHistory'
  | 'newTab'
  | 'closeTab'
  | 'toggleColumnMode'
  | 'selectNextOccurrence'
  | 'unselectOccurrence'
  | 'closeTabAlt'
  | 'quickDefinition'
  | 'nextError'
  | 'expandSelection'
  | 'shrinkSelection'
  | 'expandSelectionAlt'
  | 'shrinkSelectionAlt'
  | 'commandPalette'
  | 'compareQueries'
  | 'newTerminal';

export type Keymap = Record<ActionId, string>;

export interface EditorOptions {
  /** 단일 탭 모드: 활성 탭 하나만 표시 (DataGrip 의 single tab) */
  singleTab: boolean;
  /**
   * 탭 구성 방식
   *  perConnection: 접속(Data Source)마다 탭 세트를 따로 관리. 접속을 바꾸면 그 접속의 탭 세트로 전환
   *  perTab: 탭마다 접속을 따로 가짐. 모든 탭이 한 줄에 보임
   */
  tabScope: 'perConnection' | 'perTab';
  /**
   * SQL 포맷팅 방식
   *  layout: 원문 토큰과 주석을 유지한 채 줄 배치만 바꿈
   *  ast: sqlparser 로 구문 분석해 정규화한 뒤 줄 배치 (분석 실패·줄 주석 있는 문장은 layout 으로 처리)
   */
  formatMode: 'layout' | 'ast';
  /** 사이드바: 에디터 커서가 가리키는 테이블·컬럼·프로시저/함수의 트리 노드를 펼쳐 선택한다 (없으면 false) */
  treeSyncEditor?: boolean;
  /** 사이드바: 접속 중인 데이터베이스(현재 접속, DB 연결이 열린 접속)만 루트로 보여 준다. false 면 모든 접속 (없으면 true) */
  treeConnectedOnly?: boolean;
  /** 사이드바: 접속 트리를 접속 그룹 폴더로 묶어 보여 준다 (없으면 false) */
  treeByGroup?: boolean;
  /** JSON View: 긴 줄을 패널 너비에 맞춰 줄바꿈한다 (없으면 false) */
  jsonWrap?: boolean;
  /** JSON View: 줄을 누르면 결과 그리드를 그 컬럼으로 옮긴다 (없으면 true) */
  jsonSyncGrid?: boolean;
  /** SQL 에디터 글꼴 (CSS font-family). 없으면 기본 */
  fontFamily?: string;
  /** SQL 에디터 글꼴 크기(px). 없으면 기본 */
  fontSize?: number;
  /** 줄 높이 (글꼴 크기의 배수, 0 이면 자동) */
  lineHeight?: number;
  /** 글꼴 굵기 (CSS font-weight 값) */
  fontWeight?: string;
  /** 합자(ligature) 사용 (=>, != 등을 한 글자로) */
  fontLigatures?: boolean;
  /** 에디터에 포커스가 있을 때 Ctrl+마우스 휠로 글꼴 크기 조절 (없으면 true) */
  wheelZoom?: boolean;
}

/** 통합 터미널 설정 */
export interface TerminalOptions {
  /** 새 터미널의 셸 ID (서버가 알려 준 목록의 ID). 비우면 서버가 정한 기본 셸 (PowerShell, 로그인 셸 등) */
  defaultShell: string;
}

export interface Settings {
  templates: LiveTemplate[];
  exec: ExecOptions;
  keymap: Keymap;
  editor: EditorOptions;
  terminal: TerminalOptions;
  /**
   * 키맵 기본값 판. 2: macOS 전용 기본 키(MAC_KEYMAP)를 들인 판.
   * 없거나 1 이면 불러올 때 macOS 에서 옛 기본값 그대로인 키만 Mac 기본 키로 바꾼다 (사용자가 바꾼 키는 그대로)
   */
  keymapRev?: number;
}
