import type { TabState } from './tabs';

/**
 * 결과 그리드 하나 (탭의 하단 패널에 여러 개를 둘 수 있다: Result 1, Result 2 ...).
 * 보고 있는 결과의 값은 탭의 결과 필드(활성 탭이면 App 의 실시간 state)에 있고, 나머지 결과는 이 구조로 보관한다.
 */
export interface ResultSlot {
  id: string;
  /** 표시 번호 (Result N) */
  no: number;
  result: TabState['result'];
  gridContext: TabState['gridContext'];
  dirtyCells: TabState['dirtyCells'];
  newRows: TabState['newRows'];
  deletedRows: TabState['deletedRows'];
  selectedCell: TabState['selectedCell'];
  applySql: TabState['applySql'];
  applyError: TabState['applyError'];
  /** 이 결과의 서버 커서 (더 불러올 행이 있을 때). 커서 하나가 DB 연결 하나를 잡고 있다 */
  cursorId: string | null;
  hasMore: boolean;
  gridActive: TabState['gridActive'];
}

/** 한 탭의 결과 그리드 수. 넘으면 적용하지 않은 변경이 없는 가장 오래된 결과부터 닫는다 */
export const MAX_RESULT_SLOTS = 10;

export const newSlotId = () => `res-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

/** 탭의 결과 필드(보고 있는 결과)를 결과 하나로 */
export const slotOf = (tab: TabState): ResultSlot => ({
  id: tab.resultId,
  no: tab.resultNo,
  result: tab.result,
  gridContext: tab.gridContext,
  dirtyCells: tab.dirtyCells,
  newRows: tab.newRows,
  deletedRows: tab.deletedRows,
  selectedCell: tab.selectedCell,
  applySql: tab.applySql,
  applyError: tab.applyError,
  cursorId: tab.cursorId,
  hasMore: tab.hasMore,
  gridActive: tab.gridActive,
});

/** 결과 하나를 탭의 결과 필드(보고 있는 결과)로 */
export const withSlot = (tab: TabState, slot: ResultSlot): TabState => ({
  ...tab,
  resultId: slot.id,
  resultNo: slot.no,
  result: slot.result,
  gridContext: slot.gridContext,
  dirtyCells: slot.dirtyCells,
  newRows: slot.newRows,
  deletedRows: slot.deletedRows,
  selectedCell: slot.selectedCell,
  applySql: slot.applySql,
  applyError: slot.applyError,
  cursorId: slot.cursorId,
  hasMore: slot.hasMore,
  gridActive: slot.gridActive,
});

const emptySlot = (no: number): ResultSlot => ({
  id: newSlotId(),
  no,
  result: null,
  gridContext: null,
  dirtyCells: {},
  newRows: [],
  deletedRows: [],
  selectedCell: null,
  applySql: null,
  applyError: null,
  cursorId: null,
  hasMore: false,
  gridActive: null,
});

const pendingOf = (s: Pick<ResultSlot, 'dirtyCells' | 'newRows' | 'deletedRows'>) =>
  Object.keys(s.dirtyCells).length + s.newRows.length + s.deletedRows.length;

/** 탭의 모든 결과 (번호 순): 보고 있는 결과는 탭의 결과 필드에서 */
export const allSlots = (tab: TabState): ResultSlot[] => [...tab.resultSlots, slotOf(tab)].sort((a, b) => a.no - b.no);

/** 결과를 바꾼 뒤 닫아야 할 서버 커서와 새 탭 상태 */
export interface SlotChange {
  tab: TabState;
  closeCursors: string[];
}

/** 수동 커밋 세션에서 연 결과 커서 ID (세션의 커서는 하나뿐이라 다음 세션 실행/커밋/롤백에 서버가 닫는다) */
const sessionCursors = new Set<string>();
export const markSessionCursor = (id: string) => {
  sessionCursors.add(id);
};
export const isSessionCursor = (id: string | null) => !!id && sessionCursors.has(id);

/**
 * 보관 중인 결과의 커서를 닫는다. onlySession 이면 수동 커밋 세션에서 연 커서만 (풀 커서는 세션과 상관없이 계속 읽을 수 있다)
 */
export const dropStoredCursors = (tab: TabState, onlySession = false): SlotChange => {
  const hit = (id: string | null): id is string => !!id && (!onlySession || sessionCursors.has(id));
  const closeCursors = tab.resultSlots.flatMap((s) => (hit(s.cursorId) ? [s.cursorId] : []));
  if (closeCursors.length === 0) return { tab, closeCursors };
  const closing = new Set(closeCursors);
  closeCursors.forEach((id) => sessionCursors.delete(id));
  return {
    tab: { ...tab, resultSlots: tab.resultSlots.map((s) => (s.cursorId && closing.has(s.cursorId) ? { ...s, cursorId: null, hasMore: false } : s)) },
    closeCursors,
  };
};

/** 보고 있는 결과와 보관 중인 결과의 커서를 모두 닫는다 (활성 탭이 아닌 탭: 탭의 결과 필드가 실제 값) */
export const dropAllCursors = (tab: TabState): SlotChange => {
  const stored = dropStoredCursors(tab);
  if (!tab.cursorId) return stored;
  return { tab: { ...stored.tab, cursorId: null, hasMore: false }, closeCursors: [tab.cursorId, ...stored.closeCursors] };
};

/** 탭에 열린 결과 커서 ID (보고 있는 결과 포함) */
export const openCursorsOf = (tab: TabState): string[] =>
  allSlots(tab).flatMap((s) => (s.cursorId ? [s.cursorId] : []));

/**
 * 새 결과 그리드를 연다: 보고 있는 결과를 보관하고 빈 결과를 보고 있는 결과로 둔다.
 * 보고 있는 결과가 비어 있으면(결과 없음) 그 자리를 그대로 쓴다.
 * 보관하는 결과의 커서는 결과 그리드가 하나일 때와 같이 열어 둔다 (끝까지 읽거나, 결과를 닫거나, 서버 유휴 시간이 지나면 닫힘).
 * 결과 수가 maxSlots 를 넘으면 적용하지 않은 변경이 없는 오래된 결과부터 닫는다
 */
export const openNewSlot = (tab: TabState, maxSlots = MAX_RESULT_SLOTS): SlotChange => {
  if (!tab.result && pendingOf(tab) === 0) {
    return { tab: { ...tab, cursorId: null, hasMore: false }, closeCursors: tab.cursorId ? [tab.cursorId] : [] };
  }
  const closeCursors: string[] = [];
  let stored = [...tab.resultSlots, slotOf(tab)].sort((a, b) => a.no - b.no);

  // 결과 수 제한: 오래된(번호가 작은) 결과부터, 적용하지 않은 변경이 있는 결과는 남긴다
  while (stored.length > maxSlots - 1) {
    const i = stored.findIndex((s) => pendingOf(s) === 0);
    if (i < 0) break;
    if (stored[i].cursorId) closeCursors.push(stored[i].cursorId!);
    stored = stored.filter((_, j) => j !== i);
  }

  const next = emptySlot(Math.max(tab.resultNo, ...tab.resultSlots.map((s) => s.no)) + 1);
  return { tab: withSlot({ ...tab, resultSlots: stored }, next), closeCursors };
};

/** 보관 중인 결과로 전환한다 (보고 있는 결과는 보관). 없는 결과면 null */
export const switchSlot = (tab: TabState, id: string): TabState | null => {
  if (id === tab.resultId) return tab;
  const target = tab.resultSlots.find((s) => s.id === id);
  if (!target) return null;
  const stored = [...tab.resultSlots.filter((s) => s.id !== id), slotOf(tab)];
  return withSlot({ ...tab, resultSlots: stored }, target);
};

/**
 * 결과를 닫는다. 보고 있는 결과를 닫으면 오른쪽(없으면 왼쪽) 결과로 전환하고, 마지막 결과면 비운다 (번호는 1 로).
 * 닫은 결과의 커서는 closeCursors 로 돌려준다
 */
export const closeSlot = (tab: TabState, id: string): SlotChange | null => {
  if (id !== tab.resultId) {
    const target = tab.resultSlots.find((s) => s.id === id);
    if (!target) return null;
    return { tab: { ...tab, resultSlots: tab.resultSlots.filter((s) => s.id !== id) }, closeCursors: target.cursorId ? [target.cursorId] : [] };
  }
  const closeCursors = tab.cursorId ? [tab.cursorId] : [];
  const rest = [...tab.resultSlots].sort((a, b) => a.no - b.no);
  if (rest.length === 0) return { tab: withSlot(tab, emptySlot(1)), closeCursors };
  const next = rest.find((s) => s.no > tab.resultNo) ?? rest[rest.length - 1];
  return { tab: withSlot({ ...tab, resultSlots: rest.filter((s) => s.id !== next.id) }, next), closeCursors };
};

/** 결과에 적용하지 않은 변경이 있는지 */
export const slotHasPending = (s: Pick<ResultSlot, 'dirtyCells' | 'newRows' | 'deletedRows'>) => pendingOf(s) > 0;

/** 탭에 적용하지 않은 변경이 있는지 (보관 중인 결과 그리드도 본다). 활성 탭은 실시간 값을 넣은 탭으로 부른다 */
export const tabHasPending = (tab: Pick<TabState, 'dirtyCells' | 'newRows' | 'deletedRows' | 'resultSlots'>) =>
  slotHasPending(tab) || tab.resultSlots.some(slotHasPending);
