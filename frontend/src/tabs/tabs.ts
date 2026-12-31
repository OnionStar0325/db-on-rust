import type { CancelReport } from '../utils/cancelReport';
import { DataValue, GridContext, MultiDbRun, MultiView, QueryResult, RecordField, SelectedCell, TxMode } from '../types';
import { DEFAULT_DIFF_OPTIONS, MultiDiffOptions } from '../utils/multiDiff';
import { LEGACY_TABS_KEY, TABS_KEY, reportSave, setStoredItem, storedTabs } from '../utils/clientState';
import { PaneLayout, parseLayout } from '../app/paneLayout';
import { newSlotId } from './resultSlots';
import type { ResultSlot } from './resultSlots';
import { saveTabBodies, savedTabBody, usesTabFiles } from './tabFiles';

/** 콘솔 탭 하나의 전체 작업 상태. 활성 탭의 실시간 값은 App 의 state 에 있고, 탭 전환 시 이 구조로 보관/복원한다. */
export interface TabState {
  id: string;
  name: string;
  sql: string;
  connectionId: string | null;
  result: QueryResult | null;
  gridContext: GridContext | null;
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  newRows: DataValue[][];
  deletedRows: number[];
  selectedCell: SelectedCell | null;
  applySql: string | null;
  applyError: string | null;
  lastRun: { text: string; variables: Record<string, string> } | null;
  /** 이 탭 결과의 서버 커서 (더 불러올 행이 있을 때) */
  cursorId: string | null;
  hasMore: boolean;
  /** 마지막 커서/선택 (문서 오프셋). start/end 는 선택 범위 (이전 저장값에는 없음) */
  selection: { offset: number; selectedText: string; start?: number; end?: number };
  /** 결과 그리드의 선택 셀 (원본 행 인덱스, 컬럼 인덱스) */
  gridActive: { row: number; col: number } | null;
  /** 보고 있는 결과 그리드의 ID 와 번호 (Result N). 위의 결과 필드가 이 결과의 값이다 */
  resultId: string;
  resultNo: number;
  /** 보관 중인 다른 결과 그리드들 (보고 있는 결과 제외). 저장하지 않는다 */
  resultSlots: ResultSlot[];
  /** 최근 사용 시각 (Ctrl+E 목록 정렬용) */
  lastUsed: number;
  /** 이 탭의 트랜잭션 모드 (null = 접속의 기본 모드) */
  txMode: TxMode | null;
  /** 수동 커밋 세션에 커밋/롤백하지 않은 변경이 있는지 (서버가 알려 준 값) */
  txPending: boolean;
  /** 탭 종류: 일반 콘솔(한 접속) / 멀티 DB 탭(여러 접속에 같은 SQL 을 동시에 실행) */
  kind: TabKind;
  /** 멀티 DB 탭의 대상 접속 ID (선택 순서) */
  multiTargets: string[];
  /** 멀티 DB 탭의 마지막 실행 결과 */
  multiRun: MultiDbRun | null;
  /** 멀티 DB 결과 보기: 한 그리드로 합쳐 보기 / DB 별 탭 / 기준 DB 와의 차이 */
  multiView: MultiView;
  /** 차이 보기 설정 (기준 DB, 키, 제외 컬럼, 비교 옵션). 저장하지 않는다 */
  multiDiff: MultiDiffOptions;
  /** 멀티 DB 탭 수동 커밋: 대상 접속 ID 별 커밋하지 않은 변경 여부 (서버가 알려 준 값). txPending 은 이 중 하나라도 true */
  multiTxPending: Record<string, boolean>;
  /** 마지막 실행의 오류 (에디터 아래에 표시, 다음 실행이나 X 버튼으로 지운다). 저장하지 않는다 */
  runError: RunError[] | null;
  /** 마지막 실행을 취소했으면 어떻게 끝났는지 (결과 영역에 표시, 다음 실행이나 X 버튼으로 지운다). 저장하지 않는다 */
  cancelReport: CancelReport | null;
  /** 실행 표시: 실행 중/완료된 문장 위치 (에디터 왼쪽에 표시, 다음 실행에서 지운다). 저장하지 않는다 */
  runMarks: RunMark[] | null;
  /** 다른 탭을 보는 동안 백그라운드 실행이 끝나 새 결과가 들어왔는지 (다시 열 때 결과 그리드로 전환). 저장하지 않는다 */
  freshResult?: boolean;
  /** 테이블 정의 탭이 보여 주는 테이블 (kind = 'table') */
  tableRef?: TableRef | null;
  /** 프로시저/함수 정의를 읽는 중 (탭을 먼저 열고 읽은 정의를 나중에 넣는다). 저장하지 않는다 */
  sourceLoading?: boolean;
}

/** 테이블 정의 탭의 대상: 서버가 찾은 실제 스키마와 이름 */
export interface TableRef {
  schema: string;
  name: string;
}

/** 실행한 문장 하나의 표시: 문서 내 시작 오프셋과 상태 (실행 중 = 회전, 완료 = 녹색) */
export interface RunMark {
  offset: number;
  state: 'running' | 'done';
}

/** 실행 오류 하나: 제목(쿼리 실패/스크립트 n번째 문장 실패)과 DB 오류 메시지 */
export interface RunError {
  title: string;
  detail: string;
  /** 실패한 문장의 문서 내 시작 오프셋 (에디터에 오류 마킹). 알 수 없으면 없음 */
  offset?: number;
}

/** 일반 콘솔 / 멀티 DB 탭 / 테이블 정의 탭 (SQL 없이 테이블의 컬럼·제약조건·인덱스 등을 보여 준다) */
export type TabKind = 'sql' | 'multi' | 'table';

/** 멀티 DB 탭의 대상별 수동 커밋 세션 ID (일반 탭은 탭 ID 를 그대로 쓴다) */
export const multiSessionId = (tabId: string, connectionId: string) => `${tabId}::${connectionId}`;
/** 세션 ID 가 속한 탭 ID */
export const tabIdOfSession = (sessionId: string) => sessionId.split('::')[0];

export type { RecordField };

export const newTabId = () => `tab-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

/** console, console_1, console_2 ... 중 사용 중이지 않은 이름 (prefix 로 multi 등 다른 이름도 만든다) */
export const nextTabName = (tabs: { name: string }[], prefix = 'console'): string => {
  const used = new Set(tabs.map((t) => t.name));
  if (!used.has(prefix)) return prefix;
  for (let i = 1; ; i++) {
    const name = `${prefix}_${i}`;
    if (!used.has(name)) return name;
  }
};

export const createTab = (name: string, sql: string, connectionId: string | null, kind: TabKind = 'sql'): TabState => ({
  id: newTabId(),
  name,
  sql,
  connectionId,
  result: null,
  gridContext: null,
  dirtyCells: {},
  newRows: [],
  deletedRows: [],
  selectedCell: null,
  applySql: null,
  applyError: null,
  lastRun: null,
  cursorId: null,
  hasMore: false,
  selection: { offset: 0, selectedText: '' },
  gridActive: null,
  resultId: newSlotId(),
  resultNo: 1,
  resultSlots: [],
  lastUsed: Date.now(),
  txMode: null,
  txPending: false,
  kind,
  multiTargets: [],
  multiRun: null,
  multiView: 'merged',
  multiDiff: DEFAULT_DIFF_OPTIONS,
  multiTxPending: {},
  runError: null,
  cancelReport: null,
  runMarks: null,
});

interface PersistedTab {
  id: string;
  name: string;
  /** 본문. 파일에 따로 저장한 탭(file)에는 없다 */
  sql?: string;
  /** 본문이 서버의 탭 파일에 있다 (tabFiles) */
  file?: boolean;
  connectionId: string | null;
  lastUsed: number;
  txMode?: TxMode | null;
  /** 이전 저장값에는 없음 (= 일반 탭) */
  kind?: TabKind;
  multiTargets?: string[];
  multiView?: MultiView;
  /** 마지막 커서 위치 [offset, start, end] (이전 저장값에는 없음) */
  cursor?: [number, number, number];
  /** 테이블 정의 탭의 대상 */
  tableRef?: TableRef;
}

/** 저장된 탭(이름/SQL/접속)과 에디터 분할 배치를 복원. 없으면 기본 탭 하나 (배치가 없거나 깨졌으면 layout = null: 창 하나) */
export const loadInitialTabs = (
  defaultSql: string,
): { tabs: TabState[]; activeId: string; persisted: boolean; layout: PaneLayout | null } => {
  try {
    // 파일 저장: 새 목록, 없으면(업데이트 뒤 첫 실행) 본문까지 든 이전 형식. 이전 형식은 다음 저장 때 파일로 옮긴다
    const raw = (usesTabFiles() ? storedTabs(TABS_KEY) : null) ?? storedTabs(LEGACY_TABS_KEY);
    if (raw) {
      const saved = JSON.parse(raw) as { tabs: PersistedTab[]; activeId: string; layout?: unknown };
      if (Array.isArray(saved.tabs) && saved.tabs.length > 0) {
        const tabs = saved.tabs.map((entry) => ({ ...entry, sql: (entry.file ? savedTabBody(entry.id) : entry.sql) ?? '' })).map((p) => ({
          ...createTab(p.name, p.sql, p.connectionId, p.kind === 'multi' ? 'multi' : p.kind === 'table' && validRef(p.tableRef) ? 'table' : 'sql'),
          ...(p.kind === 'table' && validRef(p.tableRef) ? { tableRef: { schema: p.tableRef.schema, name: p.tableRef.name } } : {}),
          id: p.id,
          lastUsed: p.lastUsed ?? 0,
          txMode: p.txMode ?? null,
          multiTargets: Array.isArray(p.multiTargets) ? p.multiTargets : [],
          multiView: p.multiView === 'split' || p.multiView === 'diff' ? p.multiView : ('merged' as const),
          ...(Array.isArray(p.cursor) && p.cursor.length === 3 && p.cursor.every((n) => Number.isInteger(n) && n >= 0 && n <= p.sql.length)
            ? { selection: { offset: p.cursor[0], start: p.cursor[1], end: p.cursor[2], selectedText: p.sql.slice(p.cursor[1], p.cursor[2]) } }
            : {}),
        }));
        const activeId = tabs.some((t) => t.id === saved.activeId) ? saved.activeId : tabs[0].id;
        return { tabs, activeId, persisted: true, layout: parseLayout(saved.layout) };
      }
    }
  } catch {
    /* 손상된 저장값은 무시 */
  }
  const first = createTab('console', defaultSql, null);
  return { tabs: [first], activeId: first.id, persisted: false, layout: null };
};

const validRef = (r: unknown): r is TableRef =>
  !!r && typeof (r as TableRef).schema === 'string' && typeof (r as TableRef).name === 'string' && !!(r as TableRef).name;

export const persistTabs = (tabs: TabState[], activeId: string, layout?: PaneLayout) => {
  try {
    const files = usesTabFiles();
    if (files) saveTabBodies(tabs);
    const meta: PersistedTab[] = tabs.map((t) => ({
      id: t.id,
      name: t.name,
      ...(files && t.sql ? { file: true } : { sql: t.sql }),
      connectionId: t.connectionId,
      lastUsed: t.lastUsed,
      txMode: t.txMode,
      cursor: [t.selection.offset, t.selection.start ?? t.selection.offset, t.selection.end ?? t.selection.offset] as [number, number, number],
      ...(t.kind === 'multi' ? { kind: t.kind, multiTargets: t.multiTargets, multiView: t.multiView } : {}),
      ...(t.kind === 'table' && t.tableRef ? { kind: t.kind, tableRef: t.tableRef } : {}),
    }));
    // 데스크톱 앱 재시작에도 남도록 서버 데이터 폴더에도 보관 (clientState)
    // 창이 하나면 배치는 저장하지 않는다 (이전 형식과 같게)
    const split = layout && layout.root.kind === 'split' ? { layout } : {};
    const ok = setStoredItem(files ? TABS_KEY : LEGACY_TABS_KEY, JSON.stringify({ tabs: meta, activeId, ...split }));
    reportSave('tabs', ok ? null : { kind: 'save', detail: 'localStorage' });
  } catch {
    /* 저장 불가 환경에서는 메모리에서만 유지 */
  }
};
