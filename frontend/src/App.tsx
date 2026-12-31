import { useState, useEffect, useRef, useCallback, useMemo, useSyncExternalStore } from 'react';
import { Sidebar } from './components/Sidebar';
import { EditorArea } from './components/EditorArea';
import { TableDefinitionView } from './components/TableDefinitionView';
import { EditorPanes } from './components/EditorPanes';
import { RightPanel } from './components/RightPanel';
import { BottomPanel, ResultTabInfo } from './components/BottomPanel';
import { slotHasPending } from './tabs/resultSlots';
import { StatusBar } from './components/StatusBar';
import { VariableModal } from './components/VariableModal';
import { ApplyModal, ApplyStep } from './components/ApplyModal';
import { MultiDbQueryModal } from './components/MultiDbQueryModal';
import { DataSourceModal } from './components/DataSourceModal';
import { ResizeHandle } from './components/ResizeHandle';
import { useI18n } from './i18n';
import { SettingsModal } from './components/SettingsModal';
import type { EditorDoc, SelectionInfo } from './components/Editor';
import { disposeClosedTabModels } from './components/Editor';
import { ActionId, useSettings } from './settings';
import { useMessage } from './components/MessageDialog';
import { ConnectionProfile, QueryResult, DataValue, GridContext, ConsoleEntry, SelectedCell, MultiDbRun, MultiView, PoolStatus, ConnState, openConnectionsOf } from './types';
import { TabBar, TabItem } from './components/TabBar';
import { TabSwitcher } from './components/TabSwitcher';
import { ConnectionSwitcher } from './components/ConnectionSwitcher';
import { HistoryPalette } from './components/HistoryPalette';
import { LoginDialog } from './components/LoginDialog';
import { CommandPalette } from './components/CommandPalette';
import { CompareInput, QueryCompare } from './components/QueryCompare';
import { holdCancel } from './utils/runCancel';
import { splitOptionsFor, statementAtOffset } from './utils/sqlStatements';
import type { CursorObject } from './utils/cursorObject';
import { SchemaCacheModal } from './components/SchemaCacheModal';
import { TabState, loadInitialTabs } from './tabs/tabs';
import { useStableCallback } from './utils/useStableCallback';
import { onBeforeFlush, onSaveProblem } from './utils/clientState';
import type { SaveProblem } from './utils/clientState';
import { useBlockBrowserContextMenu } from './components/ContextMenu';
import { blockBrowserKeys } from './utils/browserKeys';
import { postJson } from './utils/api';
import { dbKindFromUrl } from './utils/dbKind';
import type { MultiDiffOptions } from './utils/multiDiff';
import { DEFAULT_SQL, NO_KEYS, RunMode, firstLine, txModeOf } from './app/helpers';
import type { AppState, FetchChunk } from './app/state';
import { clamp, fitSides, maxBottom, maxRight, maxSidebar, MIN_BOTTOM, MIN_RIGHT, MIN_SIDEBAR } from './app/panelSizes';
import { NARROW_RIGHT, NARROW_SIDEBAR, useCurrentSchema, useEditorSql, useGlobalShortcuts, useInitialConnections, useLeaveGuard, useTxHeartbeat, useViewport } from './app/hooks';
import { useCloseGuard } from './app/closeGuard';
import { unfinishedWork } from './app/unfinished';
import { CloseConfirm } from './components/CloseConfirm';
import { activeWork } from './utils/activeWork';
import { ChevronRight } from 'lucide-react';
import { ShellList, createSession, fetchShells, getSnapshot as terminalSnapshot, setAppKeys, subscribe as subscribeTerminals } from './terminal/terminalStore';
import { createCursorActions } from './app/cursorActions';
import { createTxActions } from './app/txActions';
import { createMultiDbActions } from './app/multiDbActions';
import { createQueryActions } from './app/queryActions';
import { createGridActions } from './app/gridActions';
import { GridEdits, useGridUndo } from './app/gridUndo';
import { createTabActions } from './app/tabActions';
import { createConnectionActions } from './app/connectionActions';
import { PaneLayout, PaneLeaf, reconcileLayout, resizeSplit, singlePaneLayout } from './app/paneLayout';
import { localizeServerNote } from './utils/serverNotes';

/**
 * 화면 전체를 묶는 컴포넌트. 상태(useState/useRef)와 이펙트는 여기에 두고,
 * 동작은 app/*Actions.ts 에서 이 렌더의 상태 묶음(AppState)으로 만든다.
 */
export default function App() {
  const { t } = useI18n();
  useBlockBrowserContextMenu();
  // 브라우저 기본 단축키(Ctrl+P 인쇄, Ctrl+S 저장, 화면 밖 Ctrl+A 전체 선택 등)가 앱 화면에 끼어들지 않게 한다
  useEffect(() => blockBrowserKeys(), []);
  const { settings, setExec } = useSettings();
  const message = useMessage();
  // 처음 한 번만 읽는다 (useRef 의 인자로 두면 렌더마다 저장된 탭 전체를 다시 해석한다)
  const [initialTabs] = useState(() => loadInitialTabs(DEFAULT_SQL));
  const [tabs, setTabs] = useState<TabState[]>(initialTabs.tabs);
  const [activeTabId, setActiveTabId] = useState<string>(initialTabs.activeId);
  const activeTab = tabs.find((x) => x.id === activeTabId);
  // 닫힌 탭의 에디터 모델(실행 취소 기록)을 버린다. 탭 목록이 바뀐 렌더의 에디터 모델 전환이 끝난 뒤에 실행된다
  const tabIdsKey = tabs.map((x) => x.id).join(',');
  useEffect(() => disposeClosedTabModels(tabIdsKey.split(',')), [tabIdsKey]);
  // 에디터 분할 배치. 탭 목록이 바뀌면 배치를 맞춘다 (app/paneLayout.ts 의 reconcileLayout)
  const [rawLayout, setLayout] = useState<PaneLayout>(
    () => initialTabs.layout ?? singlePaneLayout(initialTabs.tabs.map((x) => x.id), initialTabs.activeId),
  );
  const layout = useMemo(
    () => reconcileLayout(rawLayout, tabs.map((x) => x.id), activeTabId, (id) => tabs.find((x) => x.id === id)?.lastUsed ?? 0),
    [rawLayout, tabs, activeTabId],
  );
  useEffect(() => {
    if (layout !== rawLayout) setLayout(layout);
  }, [layout, rawLayout]);
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [connSwitcherOpen, setConnSwitcherOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  // 비밀번호를 저장하지 않는 접속의 비밀번호 입력 창. 접속하면 다시 실행할 쿼리(handleRun 인자)
  const [loginConn, setLoginConn] = useState<ConnectionProfile | null>(null);
  const loginRerun = useRef<[RunMode, string | undefined, boolean] | null>(null);
  // 이번 실행에서 입력 창을 닫은(취소한) 접속: 접속을 고를 때마다 다시 띄우지 않는다 (실행하면 다시 묻는다)
  const loginDismissed = useRef<Set<string>>(new Set());
  // 쿼리 비교 창. source: 에디터에서 열었으면 왼쪽 내용의 원래 범위 ('에디터에 적용' 대상)
  const [compare, setCompare] = useState<(CompareInput & { source: { tabId: string; start: number; end: number; text: string } | null }) | null>(null);
  // 스키마 캐시 관리 창 / 캐시 변경 알림 (사이드바 트리 갱신용)
  const [cacheModalOpen, setCacheModalOpen] = useState(false);
  const [cacheVersion, setCacheVersion] = useState(0);
  const [poolStatus, setPoolStatus] = useState<PoolStatus | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [gridContext, setGridContext] = useState<GridContext | null>(null);
  // 서버 커서 상태 (결과에 더 가져올 행이 있을 때)
  const [fetchInfo, setFetchInfo] = useState<{ cursorId: string | null; hasMore: boolean; loading: boolean }>({
    cursorId: null,
    hasMore: false,
    loading: false,
  });
  // 적용 대기 중인 행 단위 변경: 추가(INSERT) 행, 삭제(DELETE) 표시된 원본 행
  const [newRows, setNewRows] = useState<DataValue[][]>([]);
  const [deletedRows, setDeletedRows] = useState<Set<number>>(new Set());
  const lastRun = useRef<{ text: string; variables: Record<string, string> } | null>(null);
  const [consoleLog, setConsoleLog] = useState<ConsoleEntry[]>([]);
  const log = (e: Omit<ConsoleEntry, 'id' | 'time'>) =>
    setConsoleLog((prev) => [
      ...prev.slice(-199),
      { ...e, id: Date.now() + Math.random(), time: new Date().toLocaleTimeString() },
    ]);
  const selectionRef = useRef<SelectionInfo>(initialTabs.tabs.find((x) => x.id === initialTabs.activeId)?.selection ?? { offset: 0, selectedText: '' });
  // 활성 탭의 결과 그리드 선택 셀 (탭 전환 시 TabState.gridActive 로 보관/복원)
  const gridActiveRef = useRef<TabState['gridActive']>(null);
  const handleGridActiveChange = useCallback((cell: TabState['gridActive']) => {
    gridActiveRef.current = cell;
  }, []);
  const pendingRun = useRef<{ mode: RunMode; text: string; newResult?: boolean } | null>(null);
  // 실행 중인 탭과 탭별 취소 컨트롤러. 활성 탭이 아닌 탭의 실행은 백그라운드로 계속되고 결과는 그 탭에 들어간다
  const [runningTabs, setRunningTabs] = useState<Record<string, true>>({});
  /** 지금 실행 중인 문장을 취소할 수 없는 탭 (Oracle DDL, PL/SQL) */
  const [heldTabs, setHeldTabs] = useState<Record<string, boolean>>({});
  const runAborts = useRef(new Map<string, AbortController>());
  const startRun = useCallback((tabId: string, controller: AbortController) => {
    runAborts.current.set(tabId, controller);
    setRunningTabs((prev) => ({ ...prev, [tabId]: true }));
  }, []);
  const holdRun = useCallback((tabId: string, controller: AbortController, held: boolean) => {
    holdCancel(controller, held);
    setHeldTabs((prev) => (!!prev[tabId] === held ? prev : { ...prev, [tabId]: held }));
  }, []);
  const endRun = useCallback((tabId: string) => {
    const controller = runAborts.current.get(tabId);
    if (controller) holdRun(tabId, controller, false);
    runAborts.current.delete(tabId);
    setRunningTabs((prev) => {
      const next = { ...prev };
      delete next[tabId];
      return next;
    });
  }, [holdRun]);
  const abortOf = useCallback((tabId: string) => runAborts.current.get(tabId) ?? null, []);
  const [connections, setConnections] = useState<ConnectionProfile[]>([]);
  const [currentConnection, setCurrentConnection] = useState<ConnectionProfile | null>(null);
  // 접속 그룹 순서 (빈 그룹 포함)
  const [connectionGroups, setConnectionGroups] = useState<string[]>([]);

  // ---- 에디터 SQL 상태 (app/hooks.ts 의 useEditorSql)
  const initialTab = initialTabs.tabs.find((x) => x.id === initialTabs.activeId);
  const initialSql = initialTab?.sql ?? DEFAULT_SQL;
  // 앱을 다시 열면 활성 탭의 마지막 커서 위치로
  const { sqlRef, sql, editorDoc, handleSqlChange, replaceSql, replaceSqlRange } = useEditorSql(initialSql, initialTab?.selection);

  /** 활성 탭에서 실행 중인지 */
  const isRunning = !!runningTabs[activeTabId];
  /** 실행으로 새 조회 결과를 받을 때마다 증가 (하단 패널을 결과 그리드로 전환하는 신호) */
  const [resultSeq, setResultSeq] = useState(0);
  // 멀티 DB 실행 결과 (DB 별 결과 그리드로 표시)
  const [multiRun, setMultiRun] = useState<MultiDbRun | null>(null);
  const [queryResult, setQueryResult] = useState<QueryResult | null>(null);

  // 셀 인라인 편집 dirty state: `${rowIdx}_${colName}` => { original, current }
  const [dirtyCells, setDirtyCells] = useState<Record<string, { original: DataValue; current: DataValue }>>({});

  // 우측 패널 상태 및 선택된 셀 데이터
  // 좁은 화면(900px 미만)에서는 닫힌 상태로 시작한다 (아래 useNarrowLayout)
  const [isRightPanelOpen, setIsRightPanelOpen] = useState<boolean>(() => window.innerWidth >= NARROW_RIGHT);
  const [selectedCellData, setSelectedCellData] = useState<SelectedCell | null>(null);

  // Apply SQL 역생성 상태
  const [applySql, setApplySql] = useState<string | null>(null);
  const [applyStatements, setApplyStatements] = useState<string[]>([]);
  const [applyStep, setApplyStep] = useState<ApplyStep | null>(null);
  const [applyError, setApplyError] = useState<string | null>(null);
  const [applying, setApplying] = useState<'idle' | 'running' | 'cancelling'>('idle');
  const applyIdRef = useRef<string | null>(null);
  const [applyPreviewing, setApplyPreviewing] = useState(false);
  const applyPreviewSeq = useRef(0);

  // 모달 상태들
  const [variableModal, setVariableModal] = useState<{ isOpen: boolean; variables: string[] }>({
    isOpen: false,
    variables: [],
  });

  const [applyModalOpen, setApplyModalOpen] = useState<boolean>(false);
  /** 멀티 DB 탭의 대상 DB 선택 창 */
  const [targetPickerOpen, setTargetPickerOpen] = useState<boolean>(false);

  // 사용자가 정한 패널 크기 (px). 그릴 때는 지금 창에 맞춘 크기(sides, bottomShown)를 쓴다 (app/panelSizes.ts)
  const [sidebarW, setSidebarW] = useState<number>(256);
  // 좁은 화면: 오른쪽 패널은 열면 위에 겹쳐 띄우고, 사이드바는 버튼으로 여는 서랍이 된다 (DESIGN.md 320px / 200% 확대)
  const { w: viewportW, h: viewportH } = useViewport();
  const narrowRight = viewportW < NARROW_RIGHT;
  const narrowSidebar = viewportW < NARROW_SIDEBAR;
  const [drawerOpen, setDrawerOpen] = useState(false);
  // 넓은 화면에서 좁은 화면으로 바뀌는 순간 오른쪽 패널을 닫는다 (좁은 상태에서 직접 연 패널은 그대로 둔다)
  const wasNarrowRight = useRef(narrowRight);
  useEffect(() => {
    if (narrowRight && !wasNarrowRight.current) setIsRightPanelOpen(false);
    wasNarrowRight.current = narrowRight;
  }, [narrowRight]);
  useEffect(() => {
    if (!narrowSidebar) setDrawerOpen(false);
  }, [narrowSidebar]);
  const [rightW, setRightW] = useState<number>(320);
  const [bottomH, setBottomH] = useState<number>(256);
  const rightMode = !isRightPanelOpen ? 'closed' : narrowRight ? 'overlay' : 'open';
  const sides = fitSides(viewportW, sidebarW, rightW, rightMode);
  const bottomShown = Math.min(bottomH, maxBottom(viewportH));
  // 끌기를 시작할 때 화면에 보이던 크기
  const dragStart = useRef({ sidebarW: 256, rightW: 320, bottomH: 256 });
  const startDrag = () => (dragStart.current = { sidebarW: sides.sidebar, rightW: sides.right, bottomH: bottomShown });

  // Data Source 생성/수정 모달
  const [dsModal, setDsModal] = useState<{ isOpen: boolean; editing: ConnectionProfile | null }>({
    isOpen: false,
    editing: null,
  });

  useInitialConnections(initialTabs, setConnections, setCurrentConnection, setTabs, setConnectionGroups);

  // 접속이 바뀌면 그 접속의 기본 스키마를 조회 (쿼리는 매번 새 세션에서 실행되므로 이 값이 실제 실행 스키마)
  const { currentSchema, connError } = useCurrentSchema(currentConnection);
  // 활성 에디터 커서가 가리키는 오브젝트 (사이드바 트리 동기화). 어느 접속의 에디터에서 왔는지 함께 둔다
  const [cursorObject, setCursorObject] = useState<{ connId: string | null; obj: CursorObject | null }>({ connId: null, obj: null });

  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  useTxHeartbeat(tabsRef, setTabs, message, t);

  // 결과 커서: 같은 커서의 요청을 순서대로 보내는 체인과 미리 읽어 둔 청크 (app/cursorActions.ts)
  const cursorChain = useRef(new Map<string, Promise<unknown>>());
  const prefetched = useRef(new Map<string, Promise<FetchChunk>>());
  const activeTabIdRef = useRef(activeTabId);
  activeTabIdRef.current = activeTabId;

  const perConnection = settings.editor.tabScope === 'perConnection';
  // 접속 변경 직후(리렌더 전)에 같은 호출이 다시 들어와도 중복 처리되지 않도록 즉시 갱신하는 ref
  const currentConnRef = useRef<ConnectionProfile | null>(currentConnection);
  currentConnRef.current = currentConnection;
  const [poolTick, setPoolTick] = useState(0);
  const [columnMode, setColumnMode] = useState(false);

  const multiTargetsOf = (tab: TabState | undefined): ConnectionProfile[] =>
    (tab?.multiTargets ?? []).map((id) => connections.find((c) => c.id === id)).filter((c): c is ConnectionProfile => !!c);

  // 적용 대기 중인 변경 수 (셀 수정 + 추가 + 삭제)
  const pendingCount = Object.keys(dirtyCells).length + newRows.length + deletedRows.size;

  // 편집 가능 조건: 단일 테이블 SELECT 이고, 테이블의 키 컬럼이 결과에 모두 포함되어 있을 것
  const pkNames = gridContext?.primary_keys ?? NO_KEYS;
  const missingKeys =
    queryResult && gridContext?.table
      ? pkNames.filter((pk) => !queryResult.columns.some((c) => c.name.toLowerCase() === pk.toLowerCase()))
      : [];
  const editable = !!gridContext?.table && missingKeys.length === 0;
  const gridNotice = !gridContext
    ? null
    : !gridContext.table
    ? t('grid.readOnly')
    : missingKeys.length > 0
    ? t('grid.keyMissing', { keys: missingKeys.join(', ') })
    : null;

  // 그리드 변경 되돌리기(Ctrl+Z) / 다시 실행(Ctrl+Shift+Z)
  const restoreGridEdits = useCallback((e: GridEdits) => {
    setDirtyCells(e.dirtyCells);
    setNewRows(e.newRows);
    setDeletedRows(e.deletedRows);
  }, []);
  const gridUndo = useGridUndo({ dirtyCells, newRows, deletedRows }, restoreGridEdits);
  const resetGridUndo = gridUndo.reset; // 고정 함수 (useCallback 의존성)

  // Revert: 모든 대기 변경(셀 수정/추가/삭제) 취소
  const handleRevert = useCallback(() => {
    resetGridUndo();
    setDirtyCells({});
    setNewRows([]);
    setDeletedRows(new Set());
    setApplySql(null);
    setApplyError(null);
  }, [resetGridUndo]);

  // ---- 이 렌더의 상태 묶음과 동작 (뒤 모듈이 앞 모듈의 동작을 쓴다: 커서 → 트랜잭션 → 멀티 DB → 실행 → 그리드 → 탭 → 접속)
  const tabActionsRef = useRef<ReturnType<typeof createTabActions> | null>(null);
  const runConfirmedRef = useRef(false);
  const requestLogin = (conn: ConnectionProfile, rerun?: [RunMode, string | undefined, boolean]) => {
    loginRerun.current = rerun ?? null;
    setLoginConn(conn);
  };
  const state: AppState = {
    t, message, settings,
    tabs, setTabs, activeTabId, setActiveTabId, tabsRef, activeTabIdRef, perConnection, layout, setLayout, tabActionsRef, runConfirmedRef, requestLogin,
    connections, setConnections, currentConnection, setCurrentConnection, currentConnRef, setConnectionGroups, multiTargetsOf,
    sqlRef, replaceSql, replaceSqlRange, selectionRef, gridActiveRef,
    pendingRun, lastRun, isRunning, startRun, endRun, holdRun, abortOf, setResultSeq, multiRun, setMultiRun, log,
    queryResult, setQueryResult, gridContext, setGridContext, fetchInfo, setFetchInfo, cursorChain, prefetched,
    dirtyCells, setDirtyCells, newRows, setNewRows, deletedRows, setDeletedRows, selectedCellData, setSelectedCellData,
    applySql, setApplySql, applyStatements, setApplyStatements, applyStep, setApplyStep, applyError, setApplyError, setApplyPreviewing, applyPreviewSeq, applying, setApplying, applyIdRef, pendingCount, editable, handleRevert,
    pushGridUndo: gridUndo.push, resetGridUndo: gridUndo.reset,
    isRightPanelOpen, setIsRightPanelOpen, setVariableModal, setApplyModalOpen, setTargetPickerOpen, setCacheVersion, setPoolTick,
  };
  const cursorActions = createCursorActions(state);
  const txActions = createTxActions({ ...state, ...cursorActions });
  const multiDbActions = createMultiDbActions({ ...state, ...txActions });
  const queryActions = createQueryActions({ ...state, ...cursorActions, ...txActions, ...multiDbActions });
  const gridActions = createGridActions({ ...state, ...txActions, ...queryActions });
  const tabActions = createTabActions({ ...state, ...cursorActions, ...txActions, ...queryActions });
  tabActionsRef.current = tabActions;
  const connectionActions = createConnectionActions({ ...state, ...txActions, ...tabActions });

  const { requestChunk, fetchMore } = cursorActions;
  const { endTx, changeTxMode } = txActions;
  const { editMultiTargets, setMultiTargets } = multiDbActions;
  const { handleFormat, handleCheckVariables, resolveRunText, handleRun, runResolved, setTabRunError, handleCancel } = queryActions;
  const { triggerApplySqlGeneration, handleConfirmApply, handleCancelApply } = gridActions;
  const { switchTab, addTab, addMultiTab, openRoutineDefinition, openRoutineByName, openTableDefinition, resolveTableTab, selectConnection, closeTabs, closeTab, renameTab, persistNow, handleTableDoubleClick } = tabActions;
  const { focusPane, splitTab, openConnectionInNewPane, openConnectionTab, closePaneOf } = tabActions;
  const { handleSaveDataSource, reloadConnections, saveLayout, saveCacheSchemas, handleDeleteDataSource, handleTestDataSource, disconnectConnection } = connectionActions;

  // 다음 청크가 남아 있으면 미리 읽어 둔다 (결과를 받은 직후, 버퍼를 쓴 직후, 탭을 다시 열었을 때).
  // 청크 크기가 0(전부 한 번에)이면 커서가 없으므로 하지 않는다. 설정에서 끌 수 있다(exec.prefetch).
  useEffect(() => {
    const { cursorId, hasMore, loading } = fetchInfo;
    const size = settings.exec.fetchSize;
    if (!settings.exec.prefetch) return;
    if (!cursorId || !hasMore || loading || size <= 0 || prefetched.current.has(cursorId)) return;
    const p = requestChunk(cursorId, size);
    p.catch(() => undefined); // 실패는 버퍼를 쓸 때 처리 (그때 다시 요청)
    prefetched.current.set(cursorId, p);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fetchInfo.cursorId, fetchInfo.hasMore, fetchInfo.loading, settings.exec.fetchSize, settings.exec.prefetch]);

  // 이름/SQL/접속을 저장해 새로고침 후에도 탭을 복원
  const persistNowRef = useRef(persistNow);
  persistNowRef.current = persistNow;
  useEffect(() => {
    const timer = setTimeout(() => persistNowRef.current(), 300);
    return () => clearTimeout(timer);
  }, [tabs, activeTabId, sql, currentConnection, layout]);
  // 커넥션 풀 상태 (상태 표시줄): 접속이 바뀌거나 실행이 끝날 때 갱신.
  // 유휴 연결이 시간이 지나 닫히는 것도 보이도록 주기적으로도 다시 읽는다.
  useEffect(() => {
    if (!currentConnection || isRunning) return;
    let alive = true;
    const load = () =>
      postJson('/api/pool/status', { connection_url: currentConnection.connection_url, connection_id: currentConnection.id })
        .then((r) => (r.ok ? (r.json() as Promise<PoolStatus>) : null))
        .then((p) => alive && setPoolStatus(p))
        .catch(() => alive && setPoolStatus(null));
    load();
    const timer = setInterval(load, 10_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
    // 접속을 고른 뒤 첫 연결(기본 스키마 조회)이 끝나면 다시 읽는다 (연결 중에 읽은 상태가 남지 않게)
  }, [currentConnection?.connection_url, isRunning, queryResult, poolTick, currentSchema, connError]);

  // 지금 DB 연결이 열려 있는 접속 (사이드바가 이 접속들의 오브젝트 트리를 함께 보여 준다). 현재 접속의 풀 상태와 같은 때에 다시 읽는다
  const [connectedIds, setConnectedIds] = useState<string[]>([]);
  useEffect(() => {
    let alive = true;
    const load = () =>
      fetch('/api/pool/connected')
        .then((r) => (r.ok ? (r.json() as Promise<string[]>) : null))
        .then((ids) => alive && ids && setConnectedIds((prev) => (prev.join('\n') === ids.join('\n') ? prev : ids)))
        .catch(() => undefined);
    load();
    const timer = setInterval(load, 10_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [isRunning, queryResult, poolTick, poolStatus, connections]);

  // 접속 상태 (상태 표시줄/사이드바 인디케이터): 접속 끊기 전까지 접속됨 (서버가 connected 로 알림).
  // 이전 서버는 connected 가 없으므로 풀 연결이나 수동 커밋 세션이 하나라도 열려 있으면 접속됨
  // 접속을 고른 뒤 첫 연결(기본 스키마 조회)이 실패했으면 접속 실패 (다음 실행이 성공해 풀이 생기면 다시 접속됨)
  const connState: ConnState = !currentConnection
    ? 'none'
    : poolStatus && (poolStatus.connected || openConnectionsOf(poolStatus) > 0)
      ? 'connected'
      : isRunning || currentSchema === undefined
        ? 'connecting'
        : connError
          ? 'error'
          : 'disconnected';

  // 입력 디바운스 중에 창을 닫아도 마지막 입력을 잃지 않도록
  // (데스크톱 앱 종료 시 서버로 보내기 직전에도 최신 탭 상태를 반영)
  useEffect(() => onBeforeFlush(() => persistNowRef.current()), []);
  // 탭을 저장하거나 불러오지 못하면 알린다 (같은 탭은 다시 성공할 때까지 한 번만)
  const showSaveProblem = useStableCallback((p: SaveProblem) =>
    message.show({
      kind: 'error',
      title: t(p.kind === 'load' ? 'tab.loadFailedTitle' : 'tab.saveFailedTitle'),
      message: t(p.kind === 'load' ? 'tab.loadFailed' : 'tab.saveFailed'),
      detail: localizeServerNote(p.detail, t),
    }),
  );
  useEffect(() => onSaveProblem(showSaveProblem), [showSaveProblem]);
  useEffect(() => {
    const onHide = () => persistNowRef.current();
    window.addEventListener('pagehide', onHide);
    window.addEventListener('beforeunload', onHide);
    return () => {
      window.removeEventListener('pagehide', onHide);
      window.removeEventListener('beforeunload', onHide);
    };
  }, []);

  const handleAction = (id: ActionId) => {
    switch (id) {
      case 'run': handleRun('statement'); break;
      case 'runNewResult': handleRun('statement', undefined, true); break;
      case 'runScript': handleRun('script'); break;
      case 'explain': handleRun('explain'); break;
      case 'cancel': handleCancel(); break;
      case 'format': handleFormat(); break;
      case 'settings': setSettingsOpen(true); break;
      case 'switchTab': setSwitcherOpen(true); break;
      case 'switchConnection': setConnSwitcherOpen(true); break;
      case 'queryHistory': setHistoryOpen(true); break;
      case 'newTab': addTab(); break;
      case 'closeTab':
      case 'closeTabAlt': closeTab(activeTabId); break;
      case 'toggleColumnMode': setColumnMode((c) => !c); break;
      case 'commandPalette': setPaletteOpen(true); break;
      case 'compareQueries': void openCompare(true); break;
      case 'newTerminal': void openTerminal(); break;
      default: break; // duplicateLine / deleteLine 은 에디터가 직접 처리
    }
  };
  // 쿼리 비교 창 열기. fromEditor: 왼쪽 = 에디터의 선택 영역(없으면 커서의 문장), 오른쪽 = 클립보드 (읽을 수 없으면 빈 칸).
  // 명령 팔레트에서는 빈 창
  const openCompare = async (fromEditor: boolean) => {
    const compareKind = currentConnection ? dbKindFromUrl(currentConnection.connection_url) : 'custom';
    if (!fromEditor) {
      setCompare({ key: Date.now(), left: '', right: '', source: null, kind: compareKind });
      return;
    }
    const { selectedText, start, end, offset } = selectionRef.current;
    const sql = sqlRef.current;
    let left = '';
    let source: { tabId: string; start: number; end: number; text: string } | null = null;
    if (selectedText.trim()) {
      left = selectedText;
      if (start !== undefined && end !== undefined && sql.slice(start, end) === selectedText) source = { tabId: activeTabId, start, end, text: selectedText };
    } else {
      const kind = currentConnection ? dbKindFromUrl(currentConnection.connection_url) : null;
      const st = statementAtOffset(sql, offset, splitOptionsFor(kind));
      if (st) {
        left = sql.slice(st.start, st.end);
        source = { tabId: activeTabId, start: st.start, end: st.end, text: left };
      }
    }
    let right = '';
    try {
      right = (await navigator.clipboard?.readText?.()) ?? '';
    } catch {
      // 권한이 없거나 텍스트가 아니면 빈 칸
    }
    setCompare({ key: Date.now(), left, right, source, kind: compareKind });
  };
  // 비교 창의 왼쪽 내용으로 에디터의 원래 범위를 바꾼다. 그 사이 탭이나 원래 범위가 바뀌었으면 적용하지 않는다
  const applyCompare = (text: string): boolean => {
    const s = compare?.source;
    if (!s) return false;
    if (s.tabId !== activeTabId || sqlRef.current.slice(s.start, s.end) !== s.text) {
      message.warning(t('qcompare.applyStale'));
      return false;
    }
    replaceSqlRange(s.start, s.end, text);
    setCompare(null);
    return true;
  };

  // 에디터의 커서 위치(선택 영역이면 그 자리)에 SQL 을 넣는다 (실행 기록에서). 앞 글자가 줄바꿈이 아니면 줄을 바꿔 넣는다
  const insertSql = (text: string) => {
    const { start, end, offset } = selectionRef.current;
    const from = start ?? offset;
    const to = end ?? offset;
    const before = sqlRef.current.slice(0, from);
    replaceSqlRange(from, to, before && !before.endsWith('\n') ? `\n${text}` : text);
  };

  // ---- 통합 터미널 (하단 패널의 터미널 탭)
  const [shellList, setShellList] = useState<ShellList | null>(null);
  useEffect(() => {
    fetchShells().then(setShellList, () => setShellList(null));
  }, []);
  const terminalCount = useSyncExternalStore(subscribeTerminals, terminalSnapshot).sessions.length;
  const [terminalSeq, setTerminalSeq] = useState(0);
  // 터미널 안에서 셸로 보내지 않고 앱이 받을 단축키
  useEffect(() => {
    const k = settings.keymap;
    setAppKeys([k.newTerminal, k.commandPalette, k.settings]);
  }, [settings.keymap]);
  // 설정의 기본 셸 (이 서버에 없으면 서버 기본 셸)
  const defaultShellId =
    shellList?.shells.find((s) => s.id === settings.terminal.defaultShell)?.id ?? shellList?.default ?? shellList?.shells[0]?.id ?? null;
  // 새 터미널을 열고 터미널 탭으로 전환한다 (shellId 가 없으면 기본 셸)
  const openTerminal = useStableCallback(async (shellId?: string) => {
    let list: ShellList;
    try {
      list = await fetchShells();
    } catch (err) {
      message.error(t('terminal.loadFailed'), String(err));
      return;
    }
    setShellList(list);
    if (!list.enabled) {
      message.warning(t('terminal.disabled'));
      return;
    }
    const want = shellId ?? settings.terminal.defaultShell;
    const shell = list.shells.find((s) => s.id === want) ?? list.shells.find((s) => s.id === list.default) ?? list.shells[0];
    if (!shell) {
      message.warning(t('terminal.noShell'));
      return;
    }
    createSession(
      shell,
      {
        exited: (code) => (code === null ? t('terminal.exitedUnknown') : t('terminal.exited', { code })),
        failed: (reason) => t('terminal.failed', { reason }),
      },
      settings.editor.fontSize,
    );
    setTerminalSeq((n) => n + 1);
  });

  const handleActionRef = useRef(handleAction);
  const queryActionsRef = useRef(queryActions);
  queryActionsRef.current = queryActions;
  // (접속 관리 창이 열려 있으면 편집을 가로막지 않도록 창을 닫은 뒤에 띄운다)
  useEffect(() => {
    if (dsModal.isOpen) return;
    if (currentConnection?.login_required && !loginDismissed.current.has(currentConnection.id)) requestLogin(currentConnection);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentConnection?.id, currentConnection?.login_required, dsModal.isOpen]);
  // 사용자가 접속을 직접 고름 (사이드바, 접속 전환 목록, 접속 관리 창의 접속): 취소했던 접속도 다시 묻는다.
  // 이미 현재 접속이면 효과가 다시 돌지 않으므로 바로 띄운다
  const pickConnection = (c: ConnectionProfile) => {
    loginDismissed.current.delete(c.id);
    if (c.login_required && currentConnRef.current?.id === c.id && !dsModal.isOpen) requestLogin(c);
    void selectConnection(c);
  };
  // 비밀번호 입력 창에서 접속함: 접속 목록을 다시 읽고(입력 필요 표시가 풀림), 기다리던 쿼리가 있으면 실행한다
  const onLoggedIn = async (profile: ConnectionProfile) => {
    setLoginConn(null);
    loginDismissed.current.delete(profile.id);
    await reloadConnections();
    const rerun = loginRerun.current;
    loginRerun.current = null;
    if (rerun) setTimeout(() => void queryActionsRef.current.handleRun(...rerun), 0);
  };
  handleActionRef.current = handleAction;

  // 에디터 밖(그리드 등)에서도 전역 단축키 동작. 에디터 안에서는 Monaco 가 처리하므로 중복 실행 방지.
  useGlobalShortcuts(settings, handleActionRef, isRunning);
  // 웹 빌드: SQL 이 있는 탭이 있으면 브라우저 탭을 닫기 전에 묻는다
  // (처음 콘솔의 기본 문구만 있으면 작업이 없는 것으로 본다)
  useLeaveGuard(() => {
    const hasSql = (text: string) => text.trim() !== '' && text.trim() !== DEFAULT_SQL.trim();
    return hasSql(sqlRef.current) || tabsRef.current.some((x) => hasSql(x.sql));
  });

  // 데스크톱 앱: 닫으면 잃는 것이 있으면 닫기 전에 묻는다
  const closeGuard = useCloseGuard(
    () => unfinishedWork({ tabs: tabActions.syncedTabs(), connections, runningTabs, applyingTabId: applying === 'idle' ? null : activeTabId, work: activeWork() }),
    t('close.stuckHint'),
  );

  // 멀티 DB 결과 보기 방식 (탭별). BottomPanel 이 memo 이므로 고정 참조
  const activeTabIdForView = useRef(activeTabId);
  activeTabIdForView.current = activeTabId;
  const handleMultiViewChange = useCallback(
    (view: MultiView) => setTabs((prev) => prev.map((x) => (x.id === activeTabIdForView.current ? { ...x, multiView: view } : x))),
    [],
  );
  const handleMultiDiffChange = useCallback(
    (patch: Partial<MultiDiffOptions>) =>
      setTabs((prev) => prev.map((x) => (x.id === activeTabIdForView.current ? { ...x, multiDiff: { ...x.multiDiff, ...patch } } : x))),
    [],
  );

  // 그리드 셀 변경 핸들러
  const handleCellChange = useStableCallback(gridActions.handleCellChange);

  // 셀 클릭 시 우측 패널(JSON View / Script)과 실시간 연동
  const handleSelectCell = useStableCallback(gridActions.handleSelectCell);

  // 변경 사항이 바뀔 때마다 미리보기 SQL 갱신
  // (문장 재사용 옵션을 바꿔도 다시 만든다)
  useEffect(() => {
    triggerApplySqlGeneration();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dirtyCells, newRows, deletedRows, gridContext, settings.exec.applyReuse]);

  // Add row: 빈 행을 맨 아래에 추가
  const handleAddRow = useStableCallback(gridActions.handleAddRow);
  // 붙여넣기로 넘친 줄을 새 행으로 추가 (되돌리기 기록은 그리드가 붙여넣기 전에 남긴다)
  const handleAddRows = useCallback((added: DataValue[][]) => setNewRows((prev) => [...prev, ...added]), []);

  const handleNewRowChange = useCallback(
    (k: number, col: number, value: DataValue) =>
      setNewRows((prev) => prev.map((r, i) => (i === k ? r.map((v, c) => (c === col ? value : v)) : r))),
    [],
  );

  // Delete selected row: 새 행이면 제거, 기존 행이면 삭제 표시 토글
  const handleDeleteRow = useStableCallback(gridActions.handleDeleteRow);

  // Apply 버튼 클릭 시 모달 열기
  const handleApplyClick = useStableCallback(gridActions.handleApplyClick);

  const handleFetchMore = useStableCallback(() => fetchMore(false));
  // 결과 그리드 탭 (Result N): 보고 있는 결과는 실시간 state, 나머지는 탭에 보관한 값
  const hasPendingEdits = pendingCount > 0;
  const resultTabs = useMemo((): ResultTabInfo[] => {
    if (!activeTab) return [];
    const live: ResultTabInfo = {
      id: activeTab.resultId,
      no: activeTab.resultNo,
      table: gridContext?.table ?? '',
      rows: queryResult ? queryResult.total_rows : null,
      more: fetchInfo.hasMore,
      dirty: hasPendingEdits,
    };
    const stored = activeTab.resultSlots.map((r) => ({
      id: r.id,
      no: r.no,
      table: r.gridContext?.table ?? '',
      rows: r.result ? r.result.total_rows : null,
      more: r.hasMore,
      dirty: slotHasPending(r),
    }));
    return [...stored, live].sort((a, b) => a.no - b.no);
  }, [activeTab, gridContext, queryResult, fetchInfo.hasMore, hasPendingEdits]);
  const handleSelectResult = useStableCallback((id: string) => tabActions.switchResult(id));
  const handleCloseResult = useStableCallback((id: string) => void tabActions.closeResult(id));
  const handleFetchAll = useStableCallback(() => fetchMore(true));
  const handleClearConsole = useCallback(() => setConsoleLog([]), []);
  const handleDismissCancelReport = useCallback(
    () => setTabs((list) => list.map((x) => (x.id === activeTabIdRef.current ? { ...x, cancelReport: null } : x))),
    [setTabs],
  );

  const tabItems: TabItem[] = tabs.map((x) => {
    const live = x.id === activeTabId;
    const conn = live ? currentConnection : connections.find((c) => c.id === x.connectionId) ?? null;
    return {
      id: x.id,
      name: x.name,
      color: conn?.environment.primary_color ?? '#6b7280',
      dirty: live ? pendingCount > 0 : Object.keys(x.dirtyCells).length + x.newRows.length + x.deletedRows.length > 0,
      txPending: x.txPending,
      connectionName:
        x.kind === 'multi'
          ? multiTargetsOf(x).map((c) => c.name).join(', ') || t('multi.noTargets')
          : conn?.name ?? '-',
      preview: x.kind === 'table' && x.tableRef ? `TABLE ${x.tableRef.schema ? `${x.tableRef.schema}.` : ''}${x.tableRef.name}` : firstLine(live ? sql : x.sql),
      multi: x.kind === 'multi',
      table: x.kind === 'table',
    };
  });
  // 탭 줄은 창마다 그린다 (renderPane): 접속별 세트 모드에서는 창의 활성 탭과 같은 접속의 탭만 표시 (Ctrl+E 목록은 전체)
  // Ctrl+E 목록: 현재 탭 → 최근 사용 순
  const switcherItems = [...tabItems].sort((p, q) => {
    if (p.id === activeTabId) return -1;
    if (q.id === activeTabId) return 1;
    return (tabs.find((x) => x.id === q.id)?.lastUsed ?? 0) - (tabs.find((x) => x.id === p.id)?.lastUsed ?? 0);
  });

  // ---- 에디터 창 (분할). 포커스 창은 실시간 에디터 상태(editorDoc, 실행·트랜잭션 동작)를 쓰고,
  // 다른 창은 그 창 활성 탭의 저장된 SQL 을 보여 준다. 다른 창을 누르거나 포커스가 가면 그 창의 탭이 활성 탭이 된다.
  // (마우스를 누르는 순간 전환하므로 버튼·입력은 전환된 뒤의 동작으로 처리된다)
  const paneDocs = useRef(new Map<string, EditorDoc>());
  const docOf = (tab: { id: string; sql: string }): EditorDoc => {
    const cached = paneDocs.current.get(tab.id);
    if (cached && cached.text === tab.sql) return cached;
    const doc = { text: tab.sql, rev: 0 };
    paneDocs.current.set(tab.id, doc);
    return doc;
  };
  const noop = () => undefined;
  const renderPane = (pane: PaneLeaf) => {
    const tab = tabs.find((x) => x.id === pane.activeTabId);
    if (!tab) return null;
    const focused = pane.id === layout.focusedPaneId;
    const conn = focused ? currentConnection : connections.find((c) => c.id === tab.connectionId) ?? null;
    // 접속별 세트 모드: 창마다 그 창의 활성 탭과 같은 접속의 탭만 탭 바에 보인다
    const items = pane.tabIds
      .map((id) => tabItems.find((it) => it.id === id))
      .filter((it): it is TabItem => !!it)
      .filter((it) => !perConnection || it.id === pane.activeTabId || tabs.find((x) => x.id === it.id)?.connectionId === conn?.id);
    // 포커스 없는 창의 에디터 이벤트는 그 창이 활성으로 바뀐 경우에만 받는다 (창을 누른 자리로 커서가 옮겨지는 순간 등)
    const ifActive = <A,>(fn: (a: A) => void) => (a: A) => {
      if (activeTabIdRef.current === tab.id) fn(a);
    };
    const tabBar = (
            <TabBar
              tabs={items}
              activeId={pane.activeTabId}
              singleTab={settings.editor.singleTab}
              switchKey={settings.keymap.switchTab}
              onSelect={(id) => switchTab(id)}
              onClose={closeTab}
              onCloseMany={closeTabs}
              onAdd={addTab}
              onAddMulti={addMultiTab}
              onRename={renameTab}
              onOpenSwitcher={() => setSwitcherOpen(true)}
              focused={focused || layout.root.kind === 'pane'}
              onSplit={(id, side) => splitTab(id, side)}
              onClosePane={layout.root.kind === 'split' ? () => closePaneOf(pane.activeTabId) : undefined}
            />
    );
    return (
      <div
        className="flex-1 min-w-0 min-h-0 flex flex-col overflow-hidden overflow-clip"
        onMouseDownCapture={focused ? undefined : () => focusPane(pane.id)}
        onFocusCapture={focused ? undefined : () => focusPane(pane.id)}
      >
        {tab.kind === 'table' && tab.tableRef ? (
          <TableDefinitionView key={pane.id} tabId={tab.id} tableRef={tab.tableRef} connection={conn} tabBar={tabBar} onResolved={resolveTableTab} />
        ) : (
        <EditorArea
          key={pane.id}
          doc={focused ? editorDoc : docOf(tab)}
          modelKey={tab.id}
          onSqlChange={focused ? handleSqlChange : ifActive(handleSqlChange)}
          currentConnection={conn}
          tabBar={tabBar}
          onOpenTable={focused ? (ref) => openTableDefinition(ref) : noop}
          onOpenRoutine={focused ? (ref) => void openRoutineByName(ref) : noop}
          onCursorObject={focused ? (obj) => setCursorObject({ connId: conn?.id ?? null, obj }) : undefined}
          // 컬럼 선택 모드(Ctrl+Shift+I)는 Monaco 가 마지막에 만든 에디터의 명령으로 실행하므로 어느 창에서 와도 받는다
          onAction={focused ? handleAction : (a) => a === 'toggleColumnMode' && handleAction(a)}
          onSelectionChange={
            focused
              ? (info) => {
                  selectionRef.current = info;
                }
              : ifActive((info: SelectionInfo) => {
                  selectionRef.current = info;
                })
          }
          onCheckVariables={focused ? handleCheckVariables : noop}
          multiTargets={tab.kind === 'multi' ? multiTargetsOf(tab) : null}
          onEditTargets={focused ? editMultiTargets : noop}
          multiPending={tab.kind === 'multi' ? tab.multiTxPending : undefined}
          isRunning={!!runningTabs[tab.id]}
          cancelDisabled={!!heldTabs[tab.id]}
          schemaName={focused ? currentSchema : null}
          txMode={txModeOf(tab, conn)}
          txPending={!!tab.txPending}
          onTxModeChange={focused ? changeTxMode : noop}
          onCommit={focused ? () => endTx('commit') : noop}
          onRollback={focused ? () => endTx('rollback') : noop}
          runError={tab.runError ?? null}
          runMarks={tab.runMarks ?? null}
          onDismissError={() => setTabRunError(tab.id, null)}
          columnMode={columnMode}
          sourceLoading={!!tab.sourceLoading}
        />
        )}
      </div>
    );
  };

  const eol = useMemo(() => (sql.includes('\r\n') ? 'CRLF' : 'LF'), [sql]);
  const isProduction = currentConnection?.environment.level === 'production';
  const dirtyCount = pendingCount;

  return (
    // 바깥 틀은 overflow-clip: hidden 이면 안쪽 입력에 포커스가 갈 때 브라우저가 틀을 스크롤해 편집기가 화면 밖으로 밀린다.
    // clip 을 모르는 브라우저(Safari 16 이전)는 hidden 을 쓴다
    <div className="flex flex-col h-screen w-screen bg-jb-bg text-jb-text overflow-hidden overflow-clip font-sans select-none">
      {/* 메인 3단 DataGrip 레이아웃: 좌측 사이드바 + 중앙 (에디터 & 결과 그리드) + 우측 인스펙터 패널 */}
      <div className="flex-1 min-h-0 flex overflow-hidden overflow-clip">
        {/* [1] 좌측 커넥션 & 스키마 트리 (Database Explorer). 좁은 화면에서는 버튼으로 여는 서랍 */}
        {narrowSidebar && !drawerOpen && (
          <button
            onClick={() => setDrawerOpen(true)}
            title={t('layout.openSidebar')}
            aria-label={t('layout.openSidebar')}
            className="w-7 shrink-0 bg-jb-panel border-r border-jb-border flex flex-col items-center py-3 text-jb-muted hover:text-jb-text hover:bg-jb-hover"
          >
            <ChevronRight className="w-4 h-4 mb-3" />
            <span className="[writing-mode:vertical-rl] text-[11px] font-semibold tracking-wider uppercase">{t('sidebar.title')}</span>
          </button>
        )}
        {narrowSidebar && drawerOpen && (
          <div className="fixed inset-0 z-30 bg-black/40" onMouseDown={() => setDrawerOpen(false)} aria-hidden="true" />
        )}
        <div
          style={{ width: narrowSidebar ? Math.min(sidebarW, viewportW - 28) : sides.sidebar }}
          className={narrowSidebar ? (drawerOpen ? 'fixed inset-y-0 left-0 z-40 shadow-2xl' : 'hidden') : 'shrink-0 h-full'}
          onKeyDown={(e) => narrowSidebar && e.key === 'Escape' && setDrawerOpen(false)}
        >
          <Sidebar
            connections={connections}
            currentConnection={currentConnection}
            onSelectConnection={(c) => pickConnection(c)}
            onTableDoubleClick={handleTableDoubleClick}
            onRoutineOpen={openRoutineDefinition}
            onTableOpen={(ref, c) => openTableDefinition(ref, c)}
            connectedIds={connectedIds}
            onOpenConnection={openConnectionTab}
            onAddConnection={() => setDsModal({ isOpen: true, editing: null })}
            onEditConnection={(c) => setDsModal({ isOpen: true, editing: c })}
            reloadToken={cacheVersion}
            onOpenCacheManager={() => setCacheModalOpen(true)}
            groups={connectionGroups}
            connState={connState}
            onDisconnect={disconnectConnection}
            cursorObject={cursorObject.connId && cursorObject.connId === currentConnection?.id ? cursorObject.obj : null}
            defaultSchema={currentSchema}
          />
        </div>
        {!narrowSidebar && (
        <ResizeHandle
          direction="horizontal"
          onDragStart={startDrag}
          onDrag={(d) => {
            const from = dragStart.current;
            if (rightMode === 'open') setRightW(from.rightW);
            setSidebarW(clamp(from.sidebarW + d, MIN_SIDEBAR, maxSidebar(window.innerWidth, from.rightW, rightMode)));
          }}
        />
        )}

        {/* [2] 중앙 에디터 및 하단 결과 영역 */}
        <main className="flex-1 flex flex-col min-w-0 overflow-hidden overflow-clip">
          {/* 중앙 상단: 쿼리 에디터 영역 */}
          <div className="flex-1 min-h-0 overflow-hidden overflow-clip flex flex-col">
            <EditorPanes node={layout.root} renderPane={renderPane} onResize={(id, sizes) => setLayout(resizeSplit(layout, id, sizes))} />
          </div>

          {/* 중앙 하단: 추가 정보 및 데이터 그리드 (Services / Result 1) */}
          <ResizeHandle
            direction="vertical"
            onDragStart={startDrag}
            onDrag={(d) => setBottomH(clamp(dragStart.current.bottomH - d, MIN_BOTTOM, maxBottom(window.innerHeight)))}
          />
          <div style={{ height: bottomShown }} className="shrink-0">
            <BottomPanel
              data={queryResult}
              onCellChange={handleCellChange}
              dirtyCells={dirtyCells}
              onSelectCell={handleSelectCell}
              gridStateKey={`${activeTabId}:${activeTab?.resultId ?? ''}`}
              gridActive={gridActiveRef.current}
              onGridActiveChange={handleGridActiveChange}
              onApplyClick={handleApplyClick}
              tableName={gridContext?.table ?? ''}
              tableSchema={gridContext?.schema ?? null}
              consoleLog={consoleLog}
              onClearConsole={handleClearConsole}
              editable={editable}
              hasMore={fetchInfo.hasMore}
              fetching={fetchInfo.loading}
              fetchSize={settings.exec.fetchSize}
              onFetchMore={handleFetchMore}
              onFetchAll={handleFetchAll}
              primaryKeys={pkNames}
              notice={gridNotice}
              pendingCount={pendingCount}
              newRows={newRows}
              deletedRows={deletedRows}
              onNewRowChange={handleNewRowChange}
              onAddRow={handleAddRow}
              onAddRows={handleAddRows}
              onDeleteRow={handleDeleteRow}
              onRevert={handleRevert}
              onBeforeGridEdit={gridUndo.push}
              connections={connections}
              currentConnectionId={currentConnection?.id ?? null}
              onInsertSql={insertSql}
              onRunSql={(sql) => handleRun('statement', sql)}
              canRunSql={!isRunning && activeTab?.kind !== 'multi'}
              onUndo={gridUndo.undo}
              onRedo={gridUndo.redo}
              canUndo={gridUndo.canUndo}
              canRedo={gridUndo.canRedo}
              connectionName={currentConnection?.name ?? null}
              dbKind={currentConnection ? dbKindFromUrl(currentConnection.connection_url) : undefined}
              multiRun={multiRun}
              multiView={activeTab?.multiView ?? 'merged'}
              onMultiViewChange={handleMultiViewChange}
              multiDiff={activeTab?.multiDiff}
              onMultiDiffChange={handleMultiDiffChange}
              resultSeq={resultSeq}
              results={resultTabs}
              activeResultId={activeTab?.resultId}
              onSelectResult={handleSelectResult}
              onCloseResult={handleCloseResult}
              resultLocked={tabActions.resultLocked()}
              cancelReport={activeTab?.cancelReport}
              onDismissCancelReport={handleDismissCancelReport}
              terminalEnabled={!!shellList?.enabled}
              shells={shellList?.shells}
              defaultShellId={defaultShellId}
              onNewTerminal={openTerminal}
              newTerminalKey={settings.keymap.newTerminal}
              terminalSeq={terminalSeq}
              terminalCount={terminalCount}
            />
          </div>
        </main>

        {/* [3] 우측: 스크립트 및 JSON-VIEW 인스펙터 패널 */}
        {isRightPanelOpen && !narrowRight && (
          <ResizeHandle
            direction="horizontal"
            onDragStart={startDrag}
            onDrag={(d) => {
              const from = dragStart.current;
              setSidebarW(from.sidebarW);
              setRightW(clamp(from.rightW - d, MIN_RIGHT, maxRight(window.innerWidth, from.sidebarW)));
            }}
          />
        )}
        {/* 좁은 화면에서 연 오른쪽 패널은 편집기 위에 겹쳐 띄운다 (편집기 너비를 빼앗지 않도록) */}
        <div
          style={isRightPanelOpen ? { width: narrowRight ? Math.min(rightW, viewportW - 28) : sides.right } : undefined}
          className={isRightPanelOpen && narrowRight ? 'fixed top-0 right-0 bottom-6 z-30 shadow-2xl' : 'shrink-0 h-full'}
        >
          <RightPanel
            isOpen={isRightPanelOpen}
            onToggle={() => setIsRightPanelOpen(!isRightPanelOpen)}
            selectedCellData={selectedCellData}
            applySql={applySql}
            applyError={applyError}
            onExecuteApply={handleConfirmApply}
            isProduction={isProduction}
          />
        </div>
      </div>

      {/* [4] 최하단 DataGrip Status Bar */}
      <StatusBar
        currentConnection={currentConnection}
        queryResult={queryResult}
        dirtyCount={dirtyCount}
        eol={eol}
        hasMore={fetchInfo.hasMore}
        pool={poolStatus}
        connState={connState}
        connError={connError}
        columnMode={columnMode}
      />

      {closeGuard.work && <CloseConfirm work={closeGuard.work} onStay={closeGuard.stay} onLeave={closeGuard.leave} />}

      {/* 팝업 모달들 */}
      <VariableModal
        isOpen={variableModal.isOpen}
        onClose={() => setVariableModal({ ...variableModal, isOpen: false })}
        variables={variableModal.variables}
        onConfirm={(values) => {
          const p = pendingRun.current ?? { mode: 'statement' as RunMode, text: resolveRunText('statement') };
          pendingRun.current = null;
          runResolved(p.mode, p.text, values, p.newResult);
        }}
      />

      <ApplyModal
        isOpen={applyModalOpen}
        onClose={() => {
          setApplyModalOpen(false);
          setApplyStep(null);
        }}
        sql={applySql}
        statements={applyStatements}
        step={applyStep}
        reuse={!!settings.exec.applyReuse}
        onReuseChange={(on) => setExec({ ...settings.exec, applyReuse: on })}
        error={applyError}
        isProduction={isProduction}
        onConfirm={handleConfirmApply}
        previewing={applyPreviewing}
        applying={applying}
        onCancelApply={handleCancelApply}
      />

      <TabSwitcher
        isOpen={switcherOpen}
        tabs={switcherItems}
        activeId={activeTabId}
        switchKey={settings.keymap.switchTab}
        onSelect={switchTab}
        onClose={closeTab}
        onDismiss={() => setSwitcherOpen(false)}
        onOpenInPane={(id) => splitTab(id, 'right', layout.focusedPaneId)}
        onClosePane={layout.root.kind === 'split' ? closePaneOf : undefined}
      />

      <HistoryPalette
        isOpen={historyOpen}
        connectionId={currentConnection?.id ?? null}
        connectionName={currentConnection?.name ?? null}
        onInsert={insertSql}
        onDismiss={() => setHistoryOpen(false)}
      />

      <LoginDialog
        connection={loginConn}
        onConnected={(p) => void onLoggedIn(p)}
        onCancel={() => {
          if (loginConn) loginDismissed.current.add(loginConn.id);
          loginRerun.current = null;
          setLoginConn(null);
        }}
      />

      <CommandPalette
        isOpen={paletteOpen}
        keymap={settings.keymap}
        onRun={(id) => (id === 'compareQueries' ? void openCompare(false) : handleAction(id))}
        onDismiss={() => setPaletteOpen(false)}
      />

      <QueryCompare input={compare} canApply={!!compare?.source} onApply={applyCompare} onClose={() => setCompare(null)} />

      <ConnectionSwitcher
        isOpen={connSwitcherOpen}
        connections={connections}
        currentId={currentConnection?.id ?? null}
        switchKey={settings.keymap.switchConnection}
        onSelect={(c) => pickConnection(c)}
        onDismiss={() => setConnSwitcherOpen(false)}
        onOpenInPane={openConnectionInNewPane}
      />

      <SchemaCacheModal
        isOpen={cacheModalOpen}
        connection={currentConnection}
        onClose={() => setCacheModalOpen(false)}
        onSaveSchemas={saveCacheSchemas}
        onChanged={() => setCacheVersion((v) => v + 1)}
      />

      <SettingsModal
        isOpen={settingsOpen}
        onClose={() => setSettingsOpen(false)}
        onConnectionsChanged={reloadConnections}
        onCacheChanged={() => setCacheVersion((v) => v + 1)}
      />

      <DataSourceModal
        isOpen={dsModal.isOpen}
        connections={connections}
        groups={connectionGroups}
        onLayoutChange={saveLayout}
        initial={dsModal.editing}
        onClose={() => setDsModal({ isOpen: false, editing: null })}
        onSave={handleSaveDataSource}
        onDelete={handleDeleteDataSource}
        onTest={handleTestDataSource}
        onConnect={(c) => pickConnection(c)}
      />

      <MultiDbQueryModal
        isOpen={targetPickerOpen}
        onClose={() => setTargetPickerOpen(false)}
        connections={connections}
        initialIds={activeTab?.kind === 'multi' ? activeTab.multiTargets : []}
        onConfirm={setMultiTargets}
      />
    </div>
  );
}
