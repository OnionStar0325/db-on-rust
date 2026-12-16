import type { EditorOptions, ExecOptions, Keymap, LiveTemplate, TerminalOptions } from './types';

/** SQL 에디터 기본 글꼴 (DESIGN.md code 글꼴: 설치돼 있지 않으면 다음 글꼴로) */
export const EDITOR_FONT_FAMILY = "'JetBrains Mono', 'Fira Code', Consolas, monospace";
export const EDITOR_FONT_SIZE = 13;
/** Ctrl+휠로 바꿀 수 있는 글꼴 크기 범위 (px) */
export const EDITOR_FONT_MIN = 8;
export const EDITOR_FONT_MAX = 40;

export const DEFAULT_EDITOR: EditorOptions = {
  singleTab: false,
  tabScope: 'perConnection',
  formatMode: 'layout',
  treeSyncEditor: false,
  treeConnectedOnly: true,
  treeByGroup: false,
  fontFamily: EDITOR_FONT_FAMILY,
  fontSize: EDITOR_FONT_SIZE,
  lineHeight: 0,
  fontWeight: 'normal',
  fontLigatures: false,
  wheelZoom: true,
};

export const DEFAULT_TERMINAL: TerminalOptions = {
  defaultShell: '',
};

export const DEFAULT_EXEC: ExecOptions = {
  confirmDml: true,
  warnNoWhere: true,
  scriptStopOnError: true,
  fetchSize: 500,
  prefetch: true,
  queryTimeoutSec: 300,
};

/** DataGrip 기본 단축키를 참조한 기본 키맵 */
export const DEFAULT_KEYMAP: Keymap = {
  run: 'Ctrl+Enter',
  // 이전 결과 그리드를 남기고 새 결과 그리드(Result N)에 실행
  runNewResult: 'Ctrl+\\',
  runScript: 'Ctrl+Shift+F10',
  explain: 'Ctrl+Alt+Shift+E',
  cancel: 'Ctrl+F2',
  format: 'Ctrl+Alt+L',
  duplicateLine: 'Ctrl+D',
  deleteLine: 'Ctrl+Y',
  settings: 'Ctrl+Alt+S',
  switchTab: 'Ctrl+E',
  switchConnection: 'Ctrl+Shift+E',
  queryHistory: 'Ctrl+Alt+H',
  newTab: 'Ctrl+Alt+N',
  closeTab: 'Ctrl+F4',
  toggleColumnMode: 'Ctrl+Shift+I',
  selectNextOccurrence: 'Alt+J',
  unselectOccurrence: 'Alt+Shift+J',
  // 브라우저(웹 빌드)는 Ctrl+F4 를 브라우저 탭 닫기로 먼저 처리해 페이지에 오지 않는다: 보조 키
  closeTabAlt: 'Ctrl+Alt+W',
  // 커서 위치 오브젝트(테이블/뷰/프로시저/함수/시퀀스/시노님/별칭)의 정의 보기
  quickDefinition: 'Ctrl+Q',
  // 다음 오류 위치로 이동 (반복해서 누르면 순환)
  nextError: 'F2',
  // 선택 영역 넓히기/좁히기 (단어 → 한정 이름 → 항목/조건 → 괄호 → 절 → 문장 → 전체).
  // 웹 빌드는 Ctrl+W 를 브라우저가 탭 닫기로 먼저 처리하므로 보조 키를 함께 둔다
  expandSelection: 'Ctrl+W',
  shrinkSelection: 'Ctrl+Shift+W',
  expandSelectionAlt: 'Alt+Shift+Up',
  shrinkSelectionAlt: 'Alt+Shift+Down',
  // 명령 팔레트: 앱 동작을 이름으로 찾아 실행
  commandPalette: 'Ctrl+Shift+P',
  // 쿼리 비교: 에디터의 선택 영역(없으면 커서의 문장)과 클립보드를 비교 창에 연다
  compareQueries: 'Ctrl+Alt+D',
  // 하단 패널에 새 터미널 (VS Code 의 Ctrl+` 와 같은 키)
  newTerminal: 'Ctrl+`',
};

/**
 * macOS 기본 키맵에서 바꾸는 키. 키맵의 Ctrl 은 macOS 에서 ⌘, Alt 는 ⌥ 이다.
 * 기본 키가 macOS·브라우저 단축키와 겹치는 동작만 바꾼다.
 */
export const MAC_KEYMAP: Partial<Keymap> = {
  // ⌘Q 는 앱 종료 (웹 빌드에서는 브라우저가 끝난다). JetBrains macOS 키맵의 Quick Definition ⌥Space
  quickDefinition: 'Alt+Space',
  // ⌥⌘D 는 macOS 의 Dock 가리기 (시스템 전체 단축키)
  compareQueries: 'Ctrl+Alt+Shift+D',
  // ⌘W / ⇧⌘W 는 탭·창 닫기: 선택 영역 넓히기/좁히기는 보조 키(⌥⇧↑ / ⌥⇧↓)만 쓰고, ⌘W 는 탭 닫기로.
  // migrateKeymapForMac 은 이 순서대로 옮긴다: expandSelection 이 ⌘W 를 비운 뒤 closeTab 이 받는다
  expandSelection: '',
  shrinkSelection: '',
  closeTab: 'Ctrl+W',
  // ⌘. 은 macOS 의 취소 관례 (Mac 키보드의 F2 는 Fn 을 함께 눌러야 한다)
  cancel: 'Ctrl+.',
  // ⌥⌘H 는 macOS 의 다른 앱 가리기
  queryHistory: 'Ctrl+Alt+Y',
  // ⌘` 는 macOS 의 같은 앱 다음 창으로 이동 (시스템 전체 단축키): 새 터미널은 ⌘'
  newTerminal: "Ctrl+'",
};

/** 이 플랫폼의 기본 키맵 (macOS 는 MAC_KEYMAP 을 덮어쓴다) */
export const defaultKeymap = (mac: boolean): Keymap => (mac ? { ...DEFAULT_KEYMAP, ...MAC_KEYMAP } : { ...DEFAULT_KEYMAP });

/** 지금 키맵 기본값 판 (Settings.keymapRev) */
export const KEYMAP_REV = 3;

/** keymapRev 3 이전의 새 터미널 기본 키 (v0.2.0-rc.14) */
const OLD_NEW_TERMINAL = "Ctrl+'";

/**
 * 저장된 키맵의 새 터미널 키를 지금 기본 키로 옮긴다 (keymapRev 3 이전에 저장된 설정).
 * 옛 기본값 그대로일 때만 바꾸고, 새 키를 다른 동작이 이미 쓰고 있으면 두지 않는다.
 */
export const migrateNewTerminalKey = (keymap: Keymap, mac: boolean): Keymap => {
  const key = defaultKeymap(mac).newTerminal;
  if (keymap.newTerminal !== OLD_NEW_TERMINAL || key === OLD_NEW_TERMINAL) return keymap;
  if (Object.entries(keymap).some(([other, combo]) => other !== 'newTerminal' && combo === key)) return keymap;
  return { ...keymap, newTerminal: key };
};

/**
 * 저장된 키맵을 macOS 기본 키로 옮긴다 (keymapRev 2 이전에 저장된 설정, macOS 에서만).
 * 옛 기본값 그대로인 동작만 바꾸고, 사용자가 바꾼 키는 그대로 둔다. 바꿀 키를 다른 동작이 이미 쓰고 있으면 바꾸지 않는다.
 */
export const migrateKeymapForMac = (keymap: Keymap): Keymap => {
  const next = { ...keymap };
  for (const [id, mac] of Object.entries(MAC_KEYMAP) as [keyof Keymap, string][]) {
    if (next[id] !== DEFAULT_KEYMAP[id]) continue;
    if (mac && Object.entries(next).some(([other, combo]) => other !== id && combo === mac)) continue;
    next[id] = mac;
  }
  return next;
};

const tpl = (abbr: string, description: string, text: string): LiveTemplate => ({
  id: `default-${abbr}`,
  abbr,
  description,
  text,
  enabled: true,
});

/**
 * DataGrip 라이브 템플릿 문법
 *  $VAR$ = 탭으로 이동하는 변수 (같은 이름은 동기 편집)
 *  $END$ = 확장 후 최종 커서 위치
 *  $SELECTION$ = 선택했던 텍스트
 */
export const DEFAULT_TEMPLATES: LiveTemplate[] = [
  tpl('sel', 'SELECT ... FROM ... WHERE', 'SELECT $COLUMNS$\nFROM $TABLE$\nWHERE $CONDITION$$END$;'),
  tpl('sela', 'SELECT * FROM table', 'SELECT *\nFROM $TABLE$$END$;'),
  tpl('selc', 'SELECT count(*)', 'SELECT count(*)\nFROM $TABLE$\nWHERE $CONDITION$$END$;'),
  tpl('seld', 'SELECT DISTINCT', 'SELECT DISTINCT $COLUMN$\nFROM $TABLE$$END$;'),
  tpl('ins', 'INSERT INTO ... VALUES', 'INSERT INTO $TABLE$ ($COLUMNS$)\nVALUES ($VALUES$);$END$'),
  tpl('upd', 'UPDATE ... SET ... WHERE', 'UPDATE $TABLE$\nSET $COLUMN$ = $VALUE$\nWHERE $CONDITION$;$END$'),
  tpl('del', 'DELETE FROM ... WHERE', 'DELETE FROM $TABLE$\nWHERE $CONDITION$;$END$'),
  tpl('ij', 'INNER JOIN', 'INNER JOIN $TABLE$ $ALIAS$ ON $ALIAS$.$COLUMN$ = $OTHER$.$OTHER_COLUMN$$END$'),
  tpl('lj', 'LEFT JOIN', 'LEFT JOIN $TABLE$ $ALIAS$ ON $ALIAS$.$COLUMN$ = $OTHER$.$OTHER_COLUMN$$END$'),
  tpl('gb', 'GROUP BY ... HAVING', 'GROUP BY $COLUMN$\nHAVING count(*) > $N$$END$'),
  tpl('ob', 'ORDER BY', 'ORDER BY $COLUMN$ $DIRECTION$$END$'),
  tpl('cte', 'WITH ... AS (...)', 'WITH $NAME$ AS (\n  $QUERY$\n)\nSELECT *\nFROM $NAME$$END$'),
  tpl('case', 'CASE WHEN ... END', 'CASE\n  WHEN $CONDITION$ THEN $RESULT$\n  ELSE $DEFAULT$\nEND$END$'),
  tpl('ex', 'EXISTS subquery', 'EXISTS (SELECT 1 FROM $TABLE$ WHERE $CONDITION$)$END$'),
  tpl('crt', 'CREATE TABLE', 'CREATE TABLE $TABLE$ (\n  id INTEGER PRIMARY KEY,\n  $COLUMN$ $TYPE$\n);$END$'),
  tpl('idx', 'CREATE INDEX', 'CREATE INDEX idx_$TABLE$_$COLUMN$ ON $TABLE$ ($COLUMN$);$END$'),
  tpl('expl', 'EXPLAIN (선택 영역 감싸기)', 'EXPLAIN $SELECTION$$END$'),
];
