import { DataValue, GridContext, QueryResult, RecordField, SelectedCell, TxMode } from '../types';
import { setStoredItem } from '../utils/clientState';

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
  selection: { offset: number; selectedText: string };
  /** 결과 그리드의 선택 셀 (원본 행 인덱스, 컬럼 인덱스) */
  gridActive: { row: number; col: number } | null;
  /** 최근 사용 시각 (Ctrl+E 목록 정렬용) */
  lastUsed: number;
  /** 이 탭의 트랜잭션 모드 (null = 접속의 기본 모드) */
  txMode: TxMode | null;
  /** 수동 커밋 세션에 커밋/롤백하지 않은 변경이 있는지 (서버가 알려 준 값) */
  txPending: boolean;
}

export type { RecordField };

const STORAGE_KEY = 'dbms.tabs.v1';

export const newTabId = () => `tab-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

/** console, console_1, console_2 ... 중 사용 중이지 않은 이름 */
export const nextTabName = (tabs: { name: string }[]): string => {
  const used = new Set(tabs.map((t) => t.name));
  if (!used.has('console')) return 'console';
  for (let i = 1; ; i++) {
    const name = `console_${i}`;
    if (!used.has(name)) return name;
  }
};

export const createTab = (name: string, sql: string, connectionId: string | null): TabState => ({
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
  lastUsed: Date.now(),
  txMode: null,
  txPending: false,
});

interface PersistedTab {
  id: string;
  name: string;
  sql: string;
  connectionId: string | null;
  lastUsed: number;
  txMode?: TxMode | null;
}

/** 저장된 탭(이름/SQL/접속)을 복원. 없으면 기본 탭 하나. */
export const loadInitialTabs = (defaultSql: string): { tabs: TabState[]; activeId: string; persisted: boolean } => {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const saved = JSON.parse(raw) as { tabs: PersistedTab[]; activeId: string };
      if (Array.isArray(saved.tabs) && saved.tabs.length > 0) {
        const tabs = saved.tabs.map((p) => ({ ...createTab(p.name, p.sql, p.connectionId), id: p.id, lastUsed: p.lastUsed ?? 0, txMode: p.txMode ?? null }));
        const activeId = tabs.some((t) => t.id === saved.activeId) ? saved.activeId : tabs[0].id;
        return { tabs, activeId, persisted: true };
      }
    }
  } catch {
    /* 손상된 저장값은 무시 */
  }
  const first = createTab('console', defaultSql, null);
  return { tabs: [first], activeId: first.id, persisted: false };
};

export const persistTabs = (tabs: TabState[], activeId: string) => {
  try {
    const meta: PersistedTab[] = tabs.map((t) => ({
      id: t.id,
      name: t.name,
      sql: t.sql,
      connectionId: t.connectionId,
      lastUsed: t.lastUsed,
      txMode: t.txMode,
    }));
    // 데스크톱 앱 재시작에도 남도록 서버 데이터 폴더에도 보관 (clientState)
    setStoredItem(STORAGE_KEY, JSON.stringify({ tabs: meta, activeId }));
  } catch {
    /* 저장 불가 환경에서는 메모리에서만 유지 */
  }
};
