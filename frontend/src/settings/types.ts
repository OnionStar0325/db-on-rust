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
}

export type ActionId =
  | 'run'
  | 'runScript'
  | 'explain'
  | 'cancel'
  | 'format'
  | 'duplicateLine'
  | 'deleteLine'
  | 'settings'
  | 'switchTab'
  | 'newTab'
  | 'closeTab';

export type Keymap = Record<ActionId, string>;

export interface EditorOptions {
  /** 단일 탭 모드: 활성 탭 하나만 표시 (DataGrip 의 single tab) */
  singleTab: boolean;
}

export interface Settings {
  templates: LiveTemplate[];
  exec: ExecOptions;
  keymap: Keymap;
  editor: EditorOptions;
}
