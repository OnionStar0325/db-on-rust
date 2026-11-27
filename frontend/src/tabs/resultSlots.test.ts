import { describe, expect, it } from 'vitest';
import type { TabState } from './tabs';
import { allSlots, closeSlot, dropAllCursors, dropStoredCursors, markSessionCursor, openCursorsOf, openNewSlot, switchSlot } from './resultSlots';
import type { QueryResult } from '../types';

/** 결과 그리드에 쓰는 필드만 가진 탭 (tabs.ts 는 브라우저 저장소를 쓰므로 불러오지 않는다) */
const createTab = (): TabState =>
  ({
    resultId: 'r-first', resultNo: 1, resultSlots: [], result: null, gridContext: null, dirtyCells: {}, newRows: [], deletedRows: [],
    selectedCell: null, applySql: null, applyError: null, cursorId: null, hasMore: false, gridActive: null,
  }) as unknown as TabState;

const result = (n: number): QueryResult =>
  ({ columns: [{ name: 'id', data_type: 'int' }], rows: Array.from({ length: n }, (_, i) => ({ values: [{ type: 'Int', value: i }] })), total_rows: n, execution_time_ms: 1 }) as unknown as QueryResult;

/** 결과 n 개를 차례로 받은 탭 (i 번째 결과의 커서 = c{i}) */
const tabWith = (n: number): TabState => {
  let tab: TabState = { ...createTab(), result: result(1), cursorId: 'c1', hasMore: true };
  for (let i = 2; i <= n; i++) {
    tab = openNewSlot(tab, 99).tab;
    tab = { ...tab, result: result(i), cursorId: `c${i}`, hasMore: true };
  }
  return tab;
};

describe('openNewSlot', () => {
  it('keeps the shown result and its cursor, and shows a new empty result', () => {
    const tab = { ...createTab(), result: result(3), cursorId: 'c1', hasMore: true };
    const { tab: next, closeCursors } = openNewSlot(tab);
    expect(closeCursors).toEqual([]);
    expect(next.resultNo).toBe(2);
    expect(next.result).toBeNull();
    expect(next.cursorId).toBeNull();
    expect(next.resultSlots).toHaveLength(1);
    expect(next.resultSlots[0]).toMatchObject({ id: tab.resultId, no: 1, cursorId: 'c1', hasMore: true });
  });

  it('reuses an empty shown result instead of keeping it', () => {
    const tab = createTab();
    const { tab: next } = openNewSlot(tab);
    expect(next.resultSlots).toHaveLength(0);
    expect(next.resultNo).toBe(1);
  });

  it('keeps every stored cursor open, like a single result grid', () => {
    const { tab: next, closeCursors } = openNewSlot(tabWith(5));
    expect(closeCursors).toEqual([]);
    expect(next.resultSlots.map((s) => s.cursorId).sort()).toEqual(['c1', 'c2', 'c3', 'c4', 'c5']);
  });

  it('drops the oldest results without pending edits past maxSlots', () => {
    let tab = tabWith(3);
    // Result 1 에는 적용하지 않은 변경이 있다
    tab = { ...tab, resultSlots: tab.resultSlots.map((s) => (s.no === 1 ? { ...s, newRows: [[{ type: 'Null' }]] } : s)) };
    const { tab: next, closeCursors } = openNewSlot(tab, 3);
    expect(next.resultSlots.map((s) => s.no).sort()).toEqual([1, 3]);
    expect(closeCursors).toEqual(['c2']);
    expect(next.resultNo).toBe(4);
  });
});

describe('switchSlot / closeSlot', () => {
  it('switches the shown result and keeps the other one', () => {
    const tab = tabWith(2);
    const first = tab.resultSlots[0].id;
    const next = switchSlot(tab, first)!;
    expect(next.resultNo).toBe(1);
    expect(next.cursorId).toBe('c1');
    expect(next.resultSlots.map((s) => [s.no, s.cursorId])).toEqual([[2, 'c2']]);
    expect(allSlots(next).map((s) => s.no)).toEqual([1, 2]);
    expect(switchSlot(tab, 'missing')).toBeNull();
  });

  it('closing the shown result shows the next one and returns its cursor', () => {
    const t3 = tabWith(3);
    const shown2 = switchSlot(t3, t3.resultSlots.find((s) => s.no === 2)!.id)!;
    const { tab: next, closeCursors } = closeSlot(shown2, shown2.resultId)!;
    expect(closeCursors).toEqual(['c2']);
    expect(next.resultNo).toBe(3);
    expect(allSlots(next).map((s) => s.no)).toEqual([1, 3]);
  });

  it('closing the last result leaves an empty Result 1', () => {
    const tab = { ...createTab(), result: result(1), cursorId: 'c1', hasMore: true };
    const { tab: next, closeCursors } = closeSlot(tab, tab.resultId)!;
    expect(closeCursors).toEqual(['c1']);
    expect(next.result).toBeNull();
    expect(next.resultNo).toBe(1);
    expect(next.resultSlots).toEqual([]);
  });

  it('closing a stored result keeps the shown one', () => {
    const tab = tabWith(2);
    const { tab: next, closeCursors } = closeSlot(tab, tab.resultSlots[0].id)!;
    expect(closeCursors).toEqual(['c1']);
    expect(next.resultNo).toBe(2);
    expect(next.resultSlots).toEqual([]);
  });
});

describe('cursor cleanup', () => {
  it('lists and drops every open cursor of a tab', () => {
    const tab = tabWith(3);
    expect(openCursorsOf(tab).sort()).toEqual(['c1', 'c2', 'c3']);
    const stored = dropStoredCursors(tab);
    expect(stored.closeCursors.sort()).toEqual(['c1', 'c2']);
    expect(stored.tab.cursorId).toBe('c3');
    const all = dropAllCursors(tab);
    expect(all.closeCursors.sort()).toEqual(['c1', 'c2', 'c3']);
    expect(openCursorsOf(all.tab)).toEqual([]);
  });

  it('drops only manual-commit session cursors when asked (pool cursors stay readable)', () => {
    const tab = tabWith(3);
    markSessionCursor('c2');
    const { tab: next, closeCursors } = dropStoredCursors(tab, true);
    expect(closeCursors).toEqual(['c2']);
    expect(next.resultSlots.map((s) => s.cursorId).sort()).toEqual(['c1', null]);
  });
});
