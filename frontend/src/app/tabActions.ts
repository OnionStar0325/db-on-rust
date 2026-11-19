import { createTab, multiSessionId, nextTabName, persistTabs } from '../tabs/tabs';
import type { TabState } from '../tabs/tabs';
import type { ConnectionProfile } from '../types';
import { postJson } from '../utils/api';
import { dbKindFromUrl } from '../utils/dbKind';
import type { CursorActions } from './cursorActions';
import { topRowsQuery } from './helpers';
import type { QueryActions } from './queryActions';
import type { AppState } from './state';
import type { TxActions } from './txActions';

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
  } = s;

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

  // 저장해 둔 탭 상태를 실시간 state 로 복원
  const loadTab = (tab: TabState, connOverride?: ConnectionProfile | null) => {
    replaceSql(tab.sql);
    const conn = connOverride ?? connections.find((c) => c.id === tab.connectionId);
    if (conn) setCurrentConnection(conn);
    setQueryResult(tab.result);
    setGridContext(tab.gridContext);
    // 다른 탭의 변경으로 바뀌므로 되돌리기 기록을 비운다
    resetGridUndo();
    setDirtyCells(tab.dirtyCells);
    setNewRows(tab.newRows);
    setDeletedRows(new Set(tab.deletedRows));
    setSelectedCellData(tab.selectedCell);
    setApplySql(tab.applySql);
    setApplyError(tab.applyError);
    lastRun.current = tab.lastRun;
    setFetchInfo({ cursorId: tab.cursorId, hasMore: tab.hasMore, loading: false });
    selectionRef.current = tab.selection;
    gridActiveRef.current = tab.gridActive;
    setMultiRun(tab.multiRun);
    pendingRun.current = null;
  };

  const syncedTabs = () => tabs.map((x) => (x.id === activeTabId ? liveOf(x) : x));

  const mru = (list: TabState[]) => [...list].sort((x, y) => y.lastUsed - x.lastUsed)[0];

  // 탭 활성화: 실행 중이면 취소(결과가 다른 탭에 섞이지 않도록), 목록/활성 탭 갱신, 상태 복원
  const activate = (target: TabState, list: TabState[], conn?: ConnectionProfile | null) => {
    if (isRunning) handleCancel();
    setTabs(list.map((x) => (x.id === target.id ? { ...target, lastUsed: Date.now() } : x)));
    setActiveTabId(target.id);
    loadTab(target, conn);
  };

  const switchTab = (id: string) => {
    if (id === activeTabId) return;
    const base = syncedTabs();
    let target = base.find((x) => x.id === id);
    if (!target) return;
    // 접속이 없거나 삭제된 탭은 현재 접속에 연결
    if (!connections.some((c) => c.id === target!.connectionId) && currentConnection) {
      target = { ...target, connectionId: currentConnection.id };
    }
    activate(target, base);
  };

  const addTab = () => {
    const base = syncedTabs();
    const fresh = createTab(nextTabName(base), '', currentConnection?.id ?? null);
    activate(fresh, [...base, fresh]);
  };

  // 멀티 DB 탭 추가: 만든 뒤 대상 DB 선택 창을 연다
  const addMultiTab = () => {
    const base = syncedTabs();
    const fresh = createTab(nextTabName(base, 'multi'), '', currentConnection?.id ?? null, 'multi');
    activate(fresh, [...base, fresh]);
    setTargetPickerOpen(true);
  };

  // 사이드바에서 프로시저/함수를 더블클릭: DB 에서 정의를 읽어 새 탭(이름 = 오브젝트 이름)에 연다.
  // 같은 접속에 같은 정의가 열린 탭이 있으면 그 탭으로 전환한다.
  const openRoutineDefinition = async (r: { schema: string; name: string; is_function: boolean }) => {
    const conn = currentConnection;
    if (!conn) return;
    try {
      const res = await postJson('/api/schema/routine-source', { kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, ...r });
      type SourceResponse = {
        source: string | null;
        cached_source?: string | null;
        differs?: boolean;
        from_cache?: boolean;
        error: string | null;
      };
      const data: SourceResponse = res.ok ? await res.json() : { source: null, error: `HTTP ${res.status}` };
      if (!data.source) {
        message.error(t('app.routineSourceFailed', { name: `${r.schema}.${r.name}` }), data.error ?? '');
        return;
      }
      if (data.from_cache) {
        // DB 를 읽지 못해 캐시된 정의를 보여 준다
        message.warning(t('app.routineFromCache', { name: `${r.schema}.${r.name}`, error: data.error ?? '' }));
      } else if (data.differs) {
        // 캐시된 정의가 DB 와 다름: 캐시를 DB 기준으로 갱신할지 묻는다 (탭에는 DB 정의를 연다)
        if (await message.confirm({ message: t('app.routineCacheDiffers', { name: `${r.schema}.${r.name}` }) })) {
          const up = await postJson('/api/schema/routine-cache-update', { kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, ...r })
            .then((x) => x.json() as Promise<{ ok: boolean; error: string | null }>)
            .catch((err) => ({ ok: false, error: String(err) }));
          if (up.ok) setCacheVersion((v) => v + 1);
          else message.error(t('app.routineCacheUpdateFailed', { name: `${r.schema}.${r.name}` }), up.error ?? '');
        }
      }
      const base = syncedTabs();
      const existing = base.find((x) => x.connectionId === conn.id && x.sql === data.source);
      if (existing) {
        switchTab(existing.id);
        return;
      }
      const used = new Set(base.map((x) => x.name));
      let name = r.name;
      for (let i = 1; used.has(name); i++) name = `${r.name}_${i}`;
      const fresh = createTab(name, data.source, conn.id);
      activate(fresh, [...base, fresh], conn);
    } catch (err) {
      message.error(t('app.routineSourceFailed', { name: `${r.schema}.${r.name}` }), String(err));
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
    currentConnRef.current = conn;
    const sameSet = base.filter((x) => x.connectionId === conn.id);
    const target = sameSet.length > 0 ? mru(sameSet) : createTab(nextTabName(base), '', conn.id);
    activate(target, sameSet.length > 0 ? base : [...base, target], conn);
  };

  /**
   * 탭 여러 개를 한 번에 닫는다 (탭 우클릭 메뉴의 다른 탭/오른쪽 탭/모두 닫기).
   * 탭마다 적용 전 변경·커밋하지 않은 트랜잭션을 확인하고, 거절한 탭은 남긴다.
   */
  const closeTabs = async (ids: string[]) => {
    const closing: TabState[] = [];
    for (const id of ids) {
      const target = tabs.find((x) => x.id === id);
      if (!target) continue;
      const isActive = id === activeTabId;
      const hasPending = isActive
        ? pendingCount > 0
        : Object.keys(target.dirtyCells).length + target.newRows.length + target.deletedRows.length > 0;
      if (hasPending && !(await message.confirm({ message: t('tab.confirmClose', { name: target.name }), danger: true }))) continue;
      if (target.txPending && !(await message.confirm({ message: t('tx.confirmCloseTab', { name: target.name }), danger: true }))) continue;
      closing.push(target);
    }
    if (closing.length === 0) return;

    for (const target of closing) {
      closeCursor(target.id === activeTabId ? fetchInfo.cursorId : target.cursorId);
      // 수동 커밋 세션이 있으면 닫는다 (커밋하지 않은 변경은 롤백). 세션이 없으면 서버에서 아무 일도 없다
      void txRequest('close', { session_id: target.id });
      // 멀티 탭은 대상별 세션도 닫는다
      if (target.kind === 'multi') {
        for (const c of target.multiTargets) void txRequest('close', { session_id: multiSessionId(target.id, c) });
      }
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
    activate(mru(inScope(scopeOf(activeTarget))), rest);
  };

  const closeTab = (id: string) => closeTabs([id]);

  const renameTab = (id: string, name: string) =>
    setTabs((prev) => prev.map((x) => (x.id === id ? { ...x, name } : x)));

  // 이름/SQL/접속을 저장해 새로고침 후에도 탭을 복원
  const persistNow = () =>
    persistTabs(
      tabs.map((x) =>
        x.id === activeTabId ? { ...x, sql: sqlRef.current, connectionId: currentConnection?.id ?? x.connectionId } : x,
      ),
      activeTabId,
    );

  // 사이드바에서 테이블 더블 클릭 시 SELECT 템플릿 생성
  // 오브젝트 트리 더블클릭(Quick Query): 지금 탭의 편집 내용을 지우지 않도록 새 탭(이름 = 테이블 이름)에 연다
  const handleTableDoubleClick = (tableName: string) => {
    const kind = currentConnection ? dbKindFromUrl(currentConnection.connection_url) : 'sqlite';
    const base = syncedTabs();
    const short = tableName.split('.').pop() || tableName;
    const used = new Set(base.map((x) => x.name));
    let name = short;
    for (let i = 1; used.has(name); i++) name = `${short}_${i}`;
    const fresh = createTab(name, `-- Quick Query: ${tableName}\n${topRowsQuery(kind, tableName)};`, currentConnection?.id ?? null);
    activate(fresh, [...base, fresh]);
  };

  return {
    liveOf, loadTab, syncedTabs, activate, switchTab, addTab, addMultiTab, openRoutineDefinition, selectConnection,
    closeTabs, closeTab, renameTab, persistNow, handleTableDoubleClick,
  };
}

export type TabActions = ReturnType<typeof createTabActions>;
