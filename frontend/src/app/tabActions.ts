import { createTab, multiSessionId, nextTabName, persistTabs } from '../tabs/tabs';
import type { TabState } from '../tabs/tabs';
import { dropTableDef, getTableDef, putTableDef, reloadTableDef } from '../tabs/tableDef';
import { closeSlot, openCursorsOf, slotHasPending, switchSlot } from '../tabs/resultSlots';
import type { ConnectionProfile } from '../types';
import { postJson } from '../utils/api';
import { dbKindFromUrl } from '../utils/dbKind';
import type { CursorActions } from './cursorActions';
import { envBadgeOf, topRowsQuery } from './helpers';
import type { QueryActions } from './queryActions';
import type { AppState } from './state';
import type { TxActions } from './txActions';
import { cancelRun, isCancelHeld, stopAfterStatement } from '../utils/runCancel';
import { SplitSide, closePane, focusedPane, paneOfTab, samePane, splitWithTab } from './paneLayout';
import { localizeServerNote } from '../utils/serverNotes';

// ---------------------------------------------------------------- 콘솔 탭
export function createTabActions(
  s: AppState & Pick<CursorActions, 'closeCursor'> & Pick<TxActions, 'txRequest' | 'dropSessionCursor'> & Pick<QueryActions, 'handleCancel'>,
) {
  const {
    t, message, tabs, setTabs, activeTabId, setActiveTabId, perConnection, connections, currentConnection, setCurrentConnection,
    currentConnRef, sqlRef, replaceSql, selectionRef, gridActiveRef, pendingRun, lastRun, isRunning, multiRun, setMultiRun,
    queryResult, setQueryResult, gridContext, setGridContext, fetchInfo, setFetchInfo, dirtyCells, setDirtyCells, newRows, setNewRows,
    deletedRows, setDeletedRows, selectedCellData, setSelectedCellData, applySql, setApplySql, applyError, setApplyError, pendingCount,
    setTargetPickerOpen, setCacheVersion, closeCursor, txRequest, dropSessionCursor, handleCancel, resetGridUndo,
    layout, setLayout, setResultSeq, abortOf, activeTabIdRef, tabActionsRef, runConfirmedRef, applying,
  } = s;

  /**
   * 같은 창에서 탭을 바꾸면 활성 탭에서 실행 중인 쿼리가 취소된다: 바꾸기 전에 확인 창으로 묻는다.
   * 바로 진행해도 되면 true. 물어야 하면 false 를 돌려주고, 확인을 누르면 그때의 최신 상태로 동작(again)을 다시 실행한다
   * (확인 창이 떠 있는 동안 실행이 끝나 결과가 바뀌었을 수 있으므로 이 렌더의 값으로 이어서 하지 않는다)
   */
  const confirmRunCancel = (willCancel: boolean, again: (a: TabActions) => unknown, closing = false): boolean => {
    if (!willCancel || !isRunning || runConfirmedRef.current) return true;
    // 취소할 수 없는 문장(Oracle DDL, PL/SQL)이 실행 중이면 탭을 바꿔도 취소하지 않고 백그라운드로 계속한다
    const held = isCancelHeld(abortOf(activeTabId));
    if (held && !closing) return true;
    const tab = tabs.find((x) => x.id === activeTabId);
    void message
      .confirm({
        title: held ? undefined : t('run.cancelOnSwitchTitle'),
        message: t(held ? 'run.closeWhileHeld' : 'run.cancelOnSwitch', { name: tab?.name ?? '' }),
        envs: currentConnection ? [envBadgeOf(currentConnection)] : undefined,
        danger: true,
        confirmLabel: held ? undefined : t('run.cancelOnSwitchConfirm'),
      })
      .then((ok) => {
        const latest = tabActionsRef.current;
        if (!ok || !latest) return;
        runConfirmedRef.current = true;
        try {
          again(latest);
        } finally {
          runConfirmedRef.current = false;
        }
      });
    return false;
  };

  // 활성 탭의 실시간 작업 상태(state)를 TabState 로 스냅샷
  const liveOf = (base: TabState): TabState => ({
    ...base,
    sql: sqlRef.current,
    connectionId: currentConnection?.id ?? base.connectionId,
    result: queryResult,
    gridContext,
    dirtyCells,
    newRows,
    deletedRows: [...deletedRows],
    selectedCell: selectedCellData,
    applySql,
    applyError,
    lastRun: lastRun.current,
    cursorId: fetchInfo.cursorId,
    hasMore: fetchInfo.hasMore,
    selection: selectionRef.current,
    gridActive: gridActiveRef.current,
    multiRun,
  });

  // 탭의 보고 있는 결과 그리드를 실시간 state 로 복원
  const loadResult = (tab: TabState) => {
    setQueryResult(tab.result);
    setGridContext(tab.gridContext);
    // 다른 결과의 변경으로 바뀌므로 되돌리기 기록을 비운다
    resetGridUndo();
    setDirtyCells(tab.dirtyCells);
    setNewRows(tab.newRows);
    setDeletedRows(new Set(tab.deletedRows));
    setSelectedCellData(tab.selectedCell);
    setApplySql(tab.applySql);
    setApplyError(tab.applyError);
    setFetchInfo({ cursorId: tab.cursorId, hasMore: tab.hasMore, loading: false });
    gridActiveRef.current = tab.gridActive;
  };

  /**
   * 결과 그리드를 바꾸거나 닫을 수 있는지: 실행·더 불러오기·적용 중에는 그 응답이 보고 있는 결과로 들어가므로 바꾸지 않는다
   */
  const resultLocked = () => isRunning || fetchInfo.loading || applying !== 'idle';

  /** 활성 탭의 다른 결과 그리드(Result N)로 전환한다 */
  const switchResult = (id: string) => {
    const cur = tabs.find((x) => x.id === activeTabId);
    if (!cur || cur.resultId === id || resultLocked()) return;
    const next = switchSlot(liveOf(cur), id);
    if (!next) return;
    setTabs((list) => list.map((x) => (x.id === cur.id ? next : x)));
    loadResult(next);
  };

  /** 활성 탭의 결과 그리드를 닫는다 (그 결과의 서버 커서도 닫는다). 적용하지 않은 변경이 있으면 묻는다 */
  const closeResult = async (id: string) => {
    if (resultLocked()) return;
    const cur = tabs.find((x) => x.id === activeTabId);
    if (!cur) return;
    const live = liveOf(cur);
    const stored = live.resultSlots.find((r) => r.id === id);
    const slot = id === live.resultId ? live : stored;
    if (!slot) return;
    const n = stored ? stored.no : live.resultNo;
    if (slotHasPending(slot) && !(await message.confirm({ message: t('result.confirmClose', { n }), danger: true }))) return;
    // 확인 창을 닫은 뒤의 최신 상태로 닫는다
    const latest = tabActionsRef.current;
    if (!latest) return;
    latest.closeResultNow(id);
  };
  const closeResultNow = (id: string) => {
    if (resultLocked()) return;
    const cur = tabs.find((x) => x.id === activeTabId);
    if (!cur) return;
    const change = closeSlot(liveOf(cur), id);
    if (!change) return;
    change.closeCursors.forEach(closeCursor);
    setTabs((list) => list.map((x) => (x.id === cur.id ? change.tab : x)));
    if (id === cur.resultId) loadResult(change.tab);
  };

  // 저장해 둔 탭 상태를 실시간 state 로 복원
  const loadTab = (tab: TabState, connOverride?: ConnectionProfile | null) => {
    // 그 탭에서 마지막으로 있던 커서/선택으로 되돌린다
    replaceSql(tab.sql, tab.selection);
    const conn = connOverride ?? connections.find((c) => c.id === tab.connectionId);
    if (conn) setCurrentConnection(conn);
    loadResult(tab);
    lastRun.current = tab.lastRun;
    selectionRef.current = tab.selection;
    setMultiRun(tab.multiRun);
    pendingRun.current = null;
    // 다른 탭을 보는 동안 백그라운드 실행이 끝났으면 결과 그리드로 전환한다
    if (tab.freshResult) setResultSeq((n) => n + 1);
  };

  const syncedTabs = () => tabs.map((x) => (x.id === activeTabId ? liveOf(x) : x));

  const mru = (list: TabState[]) => [...list].sort((x, y) => y.lastUsed - x.lastUsed)[0];

  // 탭 활성화: 목록/활성 탭 갱신, 상태 복원.
  // 같은 창에서 탭을 바꾸면 실행 중인 쿼리를 취소한다 (이전과 같음). 다른 창으로 포커스를 옮기면(keepRunning) 실행은
  // 백그라운드로 계속되고, 결과는 그 탭에 들어간다
  const activate = (target: TabState, list: TabState[], conn?: ConnectionProfile | null, keepRunning = false) => {
    if (isRunning && !keepRunning && samePane(layout, activeTabId, target.id)) {
      // 취소하기로 한 뒤에 취소할 수 없는 문장으로 넘어갔으면 그 문장까지만 실행한다
      if (runConfirmedRef.current && isCancelHeld(abortOf(activeTabId))) stopAfterStatement(abortOf(activeTabId));
      else handleCancel();
    }
    setTabs(list.map((x) => (x.id === target.id ? { ...target, lastUsed: Date.now(), freshResult: false } : x)));
    setActiveTabId(target.id);
    // 리렌더 전에 들어오는 에디터 이벤트(창을 클릭한 자리의 커서 이동)가 새 활성 탭으로 가도록 바로 바꾼다
    activeTabIdRef.current = target.id;
    loadTab(target, conn);
  };

  const switchTab = (id: string, keepRunning = false) => {
    if (id === activeTabId) return;
    if (!confirmRunCancel(!keepRunning && samePane(layout, activeTabId, id), (a) => a.switchTab(id, keepRunning))) return;
    const base = syncedTabs();
    let target = base.find((x) => x.id === id);
    if (!target) return;
    // 접속이 없거나 삭제된 탭은 현재 접속에 연결
    if (!connections.some((c) => c.id === target!.connectionId) && currentConnection) {
      target = { ...target, connectionId: currentConnection.id };
    }
    // 다른 창의 탭으로 바꾸는 것은 포커스 이동이다: 실행 중인 쿼리를 취소하지 않는다
    activate(target, base, undefined, keepRunning || !samePane(layout, activeTabId, id));
  };

  /** 다른 창을 클릭/포커스: 그 창의 활성 탭으로 전환한다 (실행 중인 쿼리는 백그라운드로 계속) */
  const focusPane = (paneId: string) => {
    if (paneId === layout.focusedPaneId) return;
    const pane = focusedPane({ ...layout, focusedPaneId: paneId });
    if (pane.id === paneId) switchTab(pane.activeTabId, true);
  };

  /**
   * 탭을 새 창으로 옮겨 기준 창의 오른쪽/아래에 연다 (기준 창 = 그 탭의 창, anchorPaneId 를 주면 그 창).
   * 기준 창에 그 탭 하나만 있으면 기준 창에 빈 콘솔을 남긴다. 새 창의 탭이 활성 탭이 된다 (실행 중인 쿼리는 계속).
   * extra: 아직 목록에 없는 새 탭 (접속의 탭이 없어 새로 만든 콘솔)
   */
  const splitTab = (tabId: string, side: SplitSide, anchorPaneId?: string, extra?: TabState) => {
    let base = syncedTabs();
    if (extra) base = [...base, extra];
    let target = base.find((x) => x.id === tabId);
    if (!target) return;
    const anchor = focusedPane({ ...layout, focusedPaneId: anchorPaneId ?? paneOfTab(layout, tabId)?.id ?? layout.focusedPaneId });
    const alone = anchor.tabIds.length === 1 && anchor.tabIds[0] === tabId;
    let stay: TabState | undefined;
    if (alone) {
      stay = createTab(nextTabName(base), '', target.connectionId ?? currentConnection?.id ?? null);
      base = [...base, stay];
    }
    setLayout(splitWithTab(layout, tabId, side, anchor.id, stay?.id).layout);
    if (target.kind !== 'multi' && !connections.some((c) => c.id === target!.connectionId) && currentConnection) {
      target = { ...target, connectionId: currentConnection.id };
    }
    if (tabId === activeTabId) setTabs(base);
    else activate(target, base, undefined, true);
  };

  /**
   * 탭이 있는 창을 닫는다. 그 창의 탭은 닫지 않고 이웃 창으로 옮긴다 (활성 탭이 바뀌지 않으므로 실행 중인 쿼리도 계속된다)
   */
  const closePaneOf = (tabId: string) => {
    const pane = paneOfTab(layout, tabId);
    if (pane) setLayout(closePane(layout, pane.id));
  };

  /** 접속의 탭(가장 최근 탭, 없으면 새 콘솔)을 지금 창의 오른쪽 새 창에 연다 (접속 전환 팔레트의 Shift+Enter) */
  const openConnectionInNewPane = (conn: ConnectionProfile) => {
    const base = syncedTabs();
    const own = base.filter((x) => x.kind === 'sql' && x.connectionId === conn.id);
    if (own.length > 0) {
      splitTab(mru(own).id, 'right', layout.focusedPaneId);
      return;
    }
    const fresh = createTab(nextTabName(base), '', conn.id);
    splitTab(fresh.id, 'right', layout.focusedPaneId, fresh);
  };

  /**
   * 사이드바에서 접속을 클릭: 그 접속의 탭으로 전환한다.
   * 접속별 세트 모드는 접속 선택과 같다. 탭별 모드에서는 지금 탭을 다른 접속에 묶지 않고 그 접속의 가장 최근 탭으로 전환하며,
   * 탭이 없으면 새 콘솔을 연다
   */
  const openConnectionTab = (conn: ConnectionProfile) => {
    if (perConnection) {
      void selectConnection(conn);
      return;
    }
    if (currentConnRef.current?.id === conn.id) return;
    const base = syncedTabs();
    const own = base.filter((x) => x.kind === 'sql' && x.connectionId === conn.id);
    if (own.length > 0) {
      switchTab(mru(own).id);
      return;
    }
    if (!confirmRunCancel(true, (a) => a.openConnectionTab(conn))) return;
    const fresh = createTab(nextTabName(base), '', conn.id);
    activate(fresh, [...base, fresh], conn);
  };

  const addTab = () => {
    // 새 탭은 포커스 창(같은 창)에 열린다
    if (!confirmRunCancel(true, (a) => a.addTab())) return;
    const base = syncedTabs();
    const fresh = createTab(nextTabName(base), '', currentConnection?.id ?? null);
    activate(fresh, [...base, fresh]);
  };

  // 멀티 DB 탭 추가: 만든 뒤 대상 DB 선택 창을 연다
  const addMultiTab = () => {
    if (!confirmRunCancel(true, (a) => a.addMultiTab())) return;
    const base = syncedTabs();
    const fresh = createTab(nextTabName(base, 'multi'), '', currentConnection?.id ?? null, 'multi');
    activate(fresh, [...base, fresh]);
    setTargetPickerOpen(true);
  };

  /** 프로시저/함수 정의 탭을 먼저 열어 옮긴다 (정의를 읽는 동안 읽는 중 표시). 새 탭 ID */
  const openRoutinePlaceholder = (label: string, conn: ConnectionProfile): string => {
    const base = syncedTabs();
    const used = new Set(base.map((x) => x.name));
    let name = label;
    for (let i = 1; used.has(name); i++) name = `${label}_${i}`;
    const fresh: TabState = { ...createTab(name, '', conn.id), sourceLoading: true };
    activate(fresh, [...base, fresh], conn);
    return fresh.id;
  };

  /**
   * 읽은 정의를 미리 연 탭에 넣는다. 같은 접속에 같은 정의가 열린 탭이 있으면 그 탭으로 옮기고 이 탭은 닫는다.
   * rename: 처음 연 이름(from)을 그대로 쓰고 있으면 실제 오브젝트 이름(to)으로 바꾼다 (사용자가 바꾼 이름은 둔다)
   */
  const fillRoutineTab = (tabId: string, source: string, rename?: { from: string; to: string }) => {
    const base = syncedTabs();
    const tab = base.find((x) => x.id === tabId);
    // 읽는 동안 사용자가 탭을 닫았다
    if (!tab) return;
    const dup = base.find((x) => x.id !== tabId && !x.sourceLoading && x.connectionId === tab.connectionId && x.sql === source);
    if (dup) {
      // 미리 연 탭은 SQL 도 결과도 없으므로 확인 없이 빼고, 보고 있었으면 같은 정의 탭으로 바로 옮긴다
      const rest = base.filter((x) => x.id !== tabId);
      if (activeTabId === tabId) activate(dup, rest, undefined, true);
      else setTabs(rest);
      return;
    }
    let name = tab.name;
    if (rename && rename.from !== rename.to && (tab.name === rename.from || tab.name.startsWith(`${rename.from}_`))) {
      const used = new Set(base.filter((x) => x.id !== tabId).map((x) => x.name));
      name = rename.to;
      for (let i = 1; used.has(name); i++) name = `${rename.to}_${i}`;
    }
    const selection = { offset: 0, selectedText: '' };
    if (activeTabId === tabId) {
      replaceSql(source, selection);
      selectionRef.current = selection;
    }
    setTabs((prev) => prev.map((x) => (x.id === tabId ? { ...x, name, sql: source, selection, sourceLoading: false } : x)));
  };

  /** 정의를 읽지 못함: 미리 연 탭을 닫는다 (읽는 동안 사용자가 닫았으면 아무 일도 없다) */
  const dropRoutineTab = (tabId: string) => {
    if (tabs.some((x) => x.id === tabId)) void closeTabs([tabId]);
  };

  /** DB 에서 정의를 읽어 미리 연 탭에 넣는다. 응답을 기다리는 동안 상태가 바뀌므로 탭 갱신은 최신 동작(tabActionsRef)으로 한다 */
  const loadRoutineSource = async (
    tabId: string,
    r: { schema: string; name: string; is_function: boolean },
    conn: ConnectionProfile,
    rename?: { from: string; to: string },
  ) => {
    const latest = () => tabActionsRef.current;
    try {
      const res = await postJson('/api/schema/routine-source', { kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, connection_id: conn.id, ...r });
      type SourceResponse = {
        source: string | null;
        cached_source?: string | null;
        differs?: boolean;
        from_cache?: boolean;
        error: string | null;
      };
      const data: SourceResponse = res.ok ? await res.json() : { source: null, error: `HTTP ${res.status}` };
      if (!data.source) {
        latest()?.dropRoutineTab(tabId);
        message.error(t('app.routineSourceFailed', { name: `${r.schema}.${r.name}` }), localizeServerNote(data.error ?? '', t));
        return;
      }
      if (data.from_cache) {
        // DB 를 읽지 못해 캐시된 정의를 보여 준다
        message.warning(t('app.routineFromCache', { name: `${r.schema}.${r.name}`, error: localizeServerNote(data.error ?? '', t) }));
      } else if (data.differs) {
        // 캐시된 정의가 DB 와 다름: 캐시를 DB 기준으로 갱신할지 묻는다 (탭에는 DB 정의를 연다).
        // 묻는 동안에도 탭에서 정의를 볼 수 있도록 먼저 넣는다
        latest()?.fillRoutineTab(tabId, data.source, rename);
        if (await message.confirm({ message: t('app.routineCacheDiffers', { name: `${r.schema}.${r.name}` }) })) {
          const up = await postJson('/api/schema/routine-cache-update', { kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, connection_id: conn.id, ...r })
            .then((x) => x.json() as Promise<{ ok: boolean; error: string | null }>)
            .catch((err) => ({ ok: false, error: String(err) }));
          if (up.ok) setCacheVersion((v) => v + 1);
          else message.error(t('app.routineCacheUpdateFailed', { name: `${r.schema}.${r.name}` }), localizeServerNote(up.error ?? '', t));
        }
        return;
      }
      latest()?.fillRoutineTab(tabId, data.source, rename);
    } catch (err) {
      latest()?.dropRoutineTab(tabId);
      message.error(t('app.routineSourceFailed', { name: `${r.schema}.${r.name}` }), String(err));
    }
  };

  // 사이드바에서 프로시저/함수를 더블클릭: 새 탭(이름 = 오브젝트 이름)을 먼저 열어 옮긴 뒤 DB 에서 정의를 읽어 넣는다 (읽는 중 표시).
  // 같은 접속에 같은 정의가 열린 탭이 있으면 그 탭으로 전환한다.
  // onConn: 사이드바에서 현재 접속이 아닌 접속의 트리에서 열 때 (그 접속의 탭으로 연다)
  const openRoutineDefinition = async (r: { schema: string; name: string; is_function: boolean }, onConn?: ConnectionProfile) => {
    const conn = onConn ?? currentConnection;
    if (!conn) return;
    if (!confirmRunCancel(true, (a) => a.openRoutineDefinition(r, onConn))) return;
    const tabId = openRoutinePlaceholder(r.name, conn);
    await loadRoutineSource(tabId, r, conn);
  };

  // 에디터에서 프로시저/함수 호출 이름을 Ctrl+클릭: 새 탭을 먼저 열어 옮긴 뒤 (읽는 중 표시)
  // 스키마 캐시에서 프로시저/함수를 찾아 정의를 넣는다
  const openRoutineByName = async (ref: { schema: string | null; name: string }) => {
    const conn = currentConnection;
    if (!conn) return;
    if (!confirmRunCancel(true, (a) => a.openRoutineByName(ref))) return;
    const label = ref.schema ? `${ref.schema}.${ref.name}` : ref.name;
    const tabId = openRoutinePlaceholder(ref.name, conn);
    try {
      const res = await postJson('/api/schema/describe', {
        kind: dbKindFromUrl(conn.connection_url),
        connection_url: conn.connection_url,
        connection_id: conn.id,
        schema: ref.schema,
        name: ref.name,
        routine: true,
      });
      const d: { kind?: string; schema?: string; name?: string } = res.ok ? await res.json() : {};
      if ((d.kind !== 'FUNCTION' && d.kind !== 'PROCEDURE') || !d.name) {
        tabActionsRef.current?.dropRoutineTab(tabId);
        message.warning(t('app.routineNotFound', { name: label }));
        return;
      }
      await loadRoutineSource(tabId, { schema: d.schema ?? '', name: d.name, is_function: d.kind === 'FUNCTION' }, conn, { from: ref.name, to: d.name });
    } catch (err) {
      tabActionsRef.current?.dropRoutineTab(tabId);
      message.error(t('app.routineSourceFailed', { name: label }), String(err));
    }
  };

  // 접속 선택. 접속별 세트 모드에서는 그 접속의 탭 세트(가장 최근 탭)로 전환하고, 탭이 없으면 빈 콘솔을 만든다.
  const selectConnection = async (conn: ConnectionProfile | null, base: TabState[] = syncedTabs()) => {
    if (!conn) {
      setCurrentConnection(null);
      setTabs(base);
      return;
    }
    if (!perConnection) {
      const active = base.find((x) => x.id === activeTabId);
      // 멀티 탭의 세션은 대상 DB 에 묶여 있어 사이드바 접속과 상관없다
      if (active?.txPending && active.kind !== 'multi' && currentConnRef.current?.id !== conn.id) {
        // 탭의 수동 커밋 세션은 이전 접속에 묶여 있다: 롤백하고 닫은 뒤 바꾼다
        if (!(await message.confirm({ message: t('tx.confirmSwitchConn', { name: conn.name }), danger: true }))) return;
        void txRequest('close', { session_id: active.id });
        dropSessionCursor();
        base = base.map((x) => (x.id === active.id ? { ...x, txPending: false } : x));
      }
      currentConnRef.current = conn;
      setCurrentConnection(conn);
      setTabs(base);
      return;
    }
    if (currentConnRef.current?.id === conn.id) return;
    const sameSet = base.filter((x) => x.connectionId === conn.id);
    // 그 접속의 탭이 같은 창에 있거나 새로 만들면 지금 탭에서 실행 중인 쿼리가 취소된다
    const next = sameSet.length > 0 ? mru(sameSet) : null;
    if (!confirmRunCancel(!next || samePane(layout, activeTabId, next.id), (a) => a.selectConnection(conn))) return;
    currentConnRef.current = conn;
    const target = sameSet.length > 0 ? mru(sameSet) : createTab(nextTabName(base), '', conn.id);
    activate(target, sameSet.length > 0 ? base : [...base, target], conn);
  };

  /**
   * 탭 여러 개를 한 번에 닫는다 (탭 우클릭 메뉴의 다른 탭/오른쪽 탭/모두 닫기).
   * 탭마다 적용 전 변경·커밋하지 않은 트랜잭션을 확인하고, 거절한 탭은 남긴다.
   */
  const closeTabs = async (ids: string[]) => {
    // 실행 중인 활성 탭을 닫으면 쿼리가 취소된다: 다른 확인보다 먼저 묻는다
    if (!confirmRunCancel(ids.includes(activeTabId), (a) => a.closeTabs(ids), true)) return;
    const closing: TabState[] = [];
    for (const id of ids) {
      const target = tabs.find((x) => x.id === id);
      if (!target) continue;
      const isActive = id === activeTabId;
      // 보관 중인 결과 그리드의 변경도 본다
      const hasPending =
        (isActive ? pendingCount > 0 : slotHasPending(target)) || target.resultSlots.some(slotHasPending);
      if (hasPending && !(await message.confirm({ message: t('tab.confirmClose', { name: target.name }), danger: true }))) continue;
      if (target.txPending && !(await message.confirm({ message: t('tx.confirmCloseTab', { name: target.name }), danger: true }))) continue;
      closing.push(target);
    }
    if (closing.length === 0) return;

    for (const target of closing) {
      // 백그라운드로 실행 중인 탭이면 실행을 취소한다 (활성 탭은 아래 전환에서 취소)
      // 취소할 수 없는 문장이 실행 중이면 그 문장까지만 실행한다
      if (isCancelHeld(abortOf(target.id))) stopAfterStatement(abortOf(target.id));
      else if (target.id !== activeTabId) cancelRun(abortOf(target.id));
      // 모든 결과 그리드의 커서를 닫는다
      openCursorsOf(target.id === activeTabId ? liveOf(target) : target).forEach(closeCursor);
      // 수동 커밋 세션이 있으면 닫는다 (커밋하지 않은 변경은 롤백). 세션이 없으면 서버에서 아무 일도 없다
      void txRequest('close', { session_id: target.id });
      // 멀티 탭은 대상별 세션도 닫는다
      if (target.kind === 'multi') {
        for (const c of target.multiTargets) void txRequest('close', { session_id: multiSessionId(target.id, c) });
      }
      if (target.kind === 'table') dropTableDef(target.id);
    }

    const closed = new Set(closing.map((x) => x.id));
    const base = syncedTabs();
    let rest = base.filter((x) => !closed.has(x.id));
    const activeClosed = closed.has(activeTabId);
    const scopeOf = (target: TabState) => (target.id === activeTabId ? currentConnection?.id ?? null : target.connectionId);
    // 접속별 세트 모드에서는 같은 접속의 탭만 "남은 탭"으로 본다
    const inScope = (conn: string | null) => (perConnection && conn ? rest.filter((x) => x.connectionId === conn) : rest);

    // 마지막 탭을 닫으면 빈 콘솔 하나를 유지 (접속별 세트 모드는 접속마다)
    let fresh: TabState | null = null;
    for (const conn of new Set(closing.map(scopeOf))) {
      if (inScope(conn).length > 0) continue;
      const tab = createTab(nextTabName(rest), '', conn);
      rest = [...rest, tab];
      if (activeClosed && conn === scopeOf(closing.find((x) => x.id === activeTabId)!)) fresh = tab;
    }

    if (!activeClosed) {
      setTabs(rest);
      return;
    }
    if (fresh) {
      activate(fresh, rest);
      return;
    }
    const activeTarget = closing.find((x) => x.id === activeTabId)!;
    // 같은 창에 남은 탭을 먼저 고른다 (없으면 그 창은 닫히고 다른 창의 탭으로)
    const candidates = inScope(scopeOf(activeTarget));
    const pane = new Set(paneOfTab(layout, activeTabId)?.tabIds ?? []);
    const samePaneTabs = candidates.filter((x) => pane.has(x.id));
    activate(mru(samePaneTabs.length > 0 ? samePaneTabs : candidates), rest);
  };

  const closeTab = (id: string) => closeTabs([id]);

  const renameTab = (id: string, name: string) =>
    setTabs((prev) => prev.map((x) => (x.id === id ? { ...x, name } : x)));

  // 이름/SQL/접속을 저장해 새로고침 후에도 탭을 복원
  const persistNow = () =>
    persistTabs(
      tabs.map((x) =>
        x.id === activeTabId
          ? { ...x, sql: sqlRef.current, selection: selectionRef.current, connectionId: currentConnection?.id ?? x.connectionId }
          : x,
      ),
      activeTabId,
      layout,
    );

  // 사이드바에서 테이블 더블 클릭 시 SELECT 템플릿 생성
  // 오브젝트 트리 더블클릭(Quick Query): 지금 탭의 편집 내용을 지우지 않도록 새 탭(이름 = 테이블 이름)에 연다
  // onConn: 사이드바에서 현재 접속이 아닌 접속의 트리에서 열 때 (그 접속의 탭으로 연다)
  const handleTableDoubleClick = (tableName: string, onConn?: ConnectionProfile) => {
    if (!confirmRunCancel(true, (a) => a.handleTableDoubleClick(tableName, onConn))) return;
    const conn = onConn ?? currentConnection;
    const kind = conn ? dbKindFromUrl(conn.connection_url) : 'sqlite';
    const base = syncedTabs();
    const short = tableName.split('.').pop() || tableName;
    const used = new Set(base.map((x) => x.name));
    let name = short;
    for (let i = 1; used.has(name); i++) name = `${short}_${i}`;
    const fresh = createTab(name, `-- Quick Query: ${tableName}\n${topRowsQuery(kind, tableName)};`, conn?.id ?? null);
    activate(fresh, [...base, fresh], conn);
  };

  /**
   * 테이블 정의 탭을 연다 (에디터에서 테이블 이름 Ctrl+클릭, 사이드바 컨텍스트 메뉴).
   * 같은 접속에 그 테이블의 탭이 있으면 그 탭으로 가서 다시 읽고, 없으면 탭을 먼저 열어 옮긴 뒤 탭 안에서 읽는다 (읽는 중 표시).
   * 서버가 찾은 실제 테이블(스키마 생략, 시노님)은 resolveTableTab 으로 탭에 반영한다.
   * onConn: 사이드바에서 현재 접속이 아닌 접속의 트리에서 열 때
   */
  const openTableDefinition = (ref: { schema: string | null; name: string }, onConn?: ConnectionProfile) => {
    const conn = onConn ?? currentConnection;
    if (!conn) return;
    const base = syncedTabs();
    const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
    const existing = base.find(
      (x) => x.kind === 'table' && x.connectionId === conn.id && !!x.tableRef && same(x.tableRef.name, ref.name) && (!ref.schema || same(x.tableRef.schema, ref.schema)),
    );
    if (existing) {
      if (existing.id !== activeTabId) switchTab(existing.id);
      reloadTableDef(existing.id);
      return;
    }
    if (!confirmRunCancel(true, (a) => a.openTableDefinition(ref, onConn))) return;
    const used = new Set(base.map((x) => x.name));
    let name = ref.name;
    for (let i = 1; used.has(name); i++) name = `${ref.name}_${i}`;
    const fresh = { ...createTab(name, '', conn.id, 'table'), tableRef: { schema: ref.schema ?? '', name: ref.name } };
    activate(fresh, [...base, fresh], conn);
  };

  /**
   * 탭에서 읽은 실제 테이블을 탭에 반영한다. 같은 접속에 그 테이블의 탭이 이미 있으면 그 탭으로 옮기고 이 탭은 닫는다
   * (시노님 이름이나 스키마를 생략한 이름으로 연 탭)
   */
  const resolveTableTab = (tabId: string, target: { schema: string; name: string }) => {
    const base = syncedTabs();
    const tab = base.find((x) => x.id === tabId);
    if (!tab) return;
    const dup = base.find((x) => x.id !== tabId && x.kind === 'table' && x.connectionId === tab.connectionId && x.tableRef?.schema === target.schema && x.tableRef?.name === target.name);
    if (dup) {
      const def = getTableDef(tabId);
      if (def) putTableDef(dup.id, def);
      if (activeTabId === tabId) switchTab(dup.id, true);
      // 전환이 반영된 최신 상태에서 닫는다
      window.setTimeout(() => void tabActionsRef.current?.closeTabs([tabId]));
      return;
    }
    // 처음 열 때 쓴 이름 그대로면 실제 테이블 이름으로 바꾼다 (사용자가 바꾼 이름은 둔다)
    const requested = tab.tableRef?.name ?? '';
    const used = new Set(base.filter((x) => x.id !== tabId).map((x) => x.name));
    let name = target.name;
    for (let i = 1; used.has(name); i++) name = `${target.name}_${i}`;
    const rename = tab.name === requested || tab.name.startsWith(`${requested}_`);
    setTabs((prev) => prev.map((x) => (x.id === tabId ? { ...x, tableRef: target, ...(rename ? { name } : {}) } : x)));
  };

  return {
    openTableDefinition, resolveTableTab,
    liveOf, loadTab, syncedTabs, activate, switchTab, addTab, addMultiTab, openRoutineDefinition, openRoutineByName, fillRoutineTab, dropRoutineTab, selectConnection,
    closeTabs, closeTab, renameTab, persistNow, handleTableDoubleClick, focusPane, splitTab, openConnectionInNewPane, openConnectionTab,
    closePaneOf, switchResult, closeResult, closeResultNow, resultLocked,
  };
}

export type TabActions = ReturnType<typeof createTabActions>;
