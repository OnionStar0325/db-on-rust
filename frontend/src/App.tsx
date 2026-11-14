import { useState, useEffect, useRef, useCallback } from 'react';
import { Sidebar } from './components/Sidebar';
import { EditorArea } from './components/EditorArea';
import { RightPanel } from './components/RightPanel';
import { BottomPanel } from './components/BottomPanel';
import { StatusBar } from './components/StatusBar';
import { VariableModal } from './components/VariableModal';
import { ApplyModal } from './components/ApplyModal';
import { MultiDbQueryModal } from './components/MultiDbQueryModal';
import { DataSourceModal, DataSourceInput } from './components/DataSourceModal';
import { ResizeHandle } from './components/ResizeHandle';
import { useI18n } from './i18n';
import { SettingsModal } from './components/SettingsModal';
import type { EditorDoc, SelectionInfo } from './components/Editor';
import { ActionId, useSettings } from './settings';
import { useMessage } from './components/MessageDialog';
import { comboFromEvent } from './settings/keymap';
import { isMutating, isUnboundedWrite, splitOptionsFor, splitStatements, statementAtOffset } from './utils/sqlStatements';
import { dbKindFromUrl } from './utils/dbKind';
import { fitSelection } from './utils/formatSelection';
import { LayoutItem } from './utils/groups';
import { ConnectionProfile, QueryResult, DataValue, DatabaseKind, RowDiff, CellDiff, GridContext, ConsoleEntry, RecordField, SelectedCell, MultiDbRun, MultiDbResult, MultiView, PoolStatus, TxMode, ConnState, dbTimeOf, openConnectionsOf } from './types';
import { valuesEqual } from './utils/dataValue';
import { TabBar, TabItem } from './components/TabBar';
import { TabSwitcher } from './components/TabSwitcher';
import { SchemaCacheModal } from './components/SchemaCacheModal';
import { RunError, TabState, createTab, loadInitialTabs, multiSessionId, nextTabName, persistTabs, tabIdOfSession } from './tabs/tabs';
import { useStableCallback } from './utils/useStableCallback';
import { onBeforeFlush } from './utils/clientState';
import { useBlockBrowserContextMenu } from './components/ContextMenu';

const DEFAULT_SQL = '-- Query Console\n';

const firstLine = (sql: string) => {
  const lines = sql.split('\n').map((l) => l.trim()).filter(Boolean);
  return (lines.find((l) => !l.startsWith('--')) ?? lines[0] ?? '').slice(0, 80);
};

type RunMode = 'statement' | 'script' | 'explain';

/** DB별 Explain 접두사 (미지원이면 null) */
/** Explain: 선행 문장(같은 세션에서 먼저 실행)과 결과를 읽는 본 쿼리. 미지원 DB 는 null */
const explainPlan = (kind: DatabaseKind, text: string): { pre: string[]; main: string } | null => {
  switch (kind) {
    case 'sqlite': return { pre: [], main: `EXPLAIN QUERY PLAN ${text}` };
    case 'postgres':
    case 'mysql': return { pre: [], main: `EXPLAIN ${text}` };
    // Oracle: 계획을 PLAN_TABLE(세션 전용)에 저장한 뒤 같은 세션에서 DBMS_XPLAN 으로 읽는다
    case 'oracle':
      return { pre: [`EXPLAIN PLAN FOR ${text}`], main: 'SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY())' };
    default: return null;
  }
};

/** DB 별 "상위 N행" 조회 문법 */
const topRowsQuery = (kind: DatabaseKind, table: string, n = 100): string =>
  kind === 'oracle'
    ? `SELECT * FROM ${table} FETCH FIRST ${n} ROWS ONLY`
    : kind === 'mssql'
    ? `SELECT TOP ${n} * FROM ${table}`
    : `SELECT * FROM ${table} LIMIT ${n}`;

/** 새 세션의 기본 스키마를 묻는 쿼리 (SQLite 는 항상 main 이라 조회하지 않음) */
const currentSchemaQuery = (kind: DatabaseKind): string | null => {
  switch (kind) {
    case 'postgres': return 'SELECT current_schema()';
    case 'mysql': return 'SELECT DATABASE()';
    case 'mssql': return 'SELECT SCHEMA_NAME()';
    case 'oracle': return "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL";
    default: return null;
  }
};

const preview = (sql: string) => (sql.length > 400 ? sql.slice(0, 400) + '…' : sql);

/** 에디터 입력이 멈춘 뒤 렌더용 sql 상태에 반영하기까지의 지연 (ms) */
/** 탭의 트랜잭션 모드: 탭에서 고른 값, 없으면 접속의 기본값. 커밋하지 않은 변경이 남아 있으면 항상 수동 */
/** 접속의 환경 이름 (확인 문구용) */
const envNameOf = (c: ConnectionProfile): string =>
  typeof c.environment.level === 'string' ? c.environment.level : c.environment.level.custom;

// 멀티 DB 탭은 접속 기본값을 따르지 않고 탭 설정만 본다 (기본 자동 커밋)
const txModeOf = (tab: TabState, conn: ConnectionProfile | null): TxMode =>
  tab.txPending ? 'manual' : tab.txMode ?? (tab.kind !== 'multi' && conn?.manual_commit ? 'manual' : 'auto');

const SQL_COMMIT_DELAY = 300;
/** 키 컬럼이 없을 때 넘기는 고정 배열 (매 렌더 새 배열이면 memo 된 그리드가 다시 그려진다) */
const NO_KEYS: string[] = [];

export default function App() {
  const { t } = useI18n();
  useBlockBrowserContextMenu();
  const { settings } = useSettings();
  const message = useMessage();
  const initialTabs = useRef(loadInitialTabs(DEFAULT_SQL)).current;
  const [tabs, setTabs] = useState<TabState[]>(initialTabs.tabs);
  const [activeTabId, setActiveTabId] = useState<string>(initialTabs.activeId);
  const activeTab = tabs.find((x) => x.id === activeTabId);
  const [switcherOpen, setSwitcherOpen] = useState(false);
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
  const selectionRef = useRef<SelectionInfo>({ offset: 0, selectedText: '' });
  // 활성 탭의 결과 그리드 선택 셀 (탭 전환 시 TabState.gridActive 로 보관/복원)
  const gridActiveRef = useRef<TabState['gridActive']>(null);
  const handleGridActiveChange = useCallback((cell: TabState['gridActive']) => {
    gridActiveRef.current = cell;
  }, []);
  const pendingRun = useRef<{ mode: RunMode; text: string } | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const [connections, setConnections] = useState<ConnectionProfile[]>([]);
  const [currentConnection, setCurrentConnection] = useState<ConnectionProfile | null>(null);
  // 접속 그룹 순서 (빈 그룹 포함)
  const [connectionGroups, setConnectionGroups] = useState<string[]>([]);

  // ---- 에디터 SQL 상태
  // sqlRef: 에디터의 최신 내용. 키 입력마다 갱신되지만 리렌더를 일으키지 않는다. 실행/포맷 등 핸들러는 항상 이것을 읽는다.
  // sql: 렌더용 스냅샷 (탭 미리보기, 탭 저장, 멀티 DB 모달). 입력이 멈춘 뒤(SQL_COMMIT_DELAY) 갱신된다.
  // editorDoc: 바깥에서 에디터 내용을 교체할 때(탭 전환, 포맷, 빠른 조회) 사용. rev 가 바뀔 때만 에디터에 반영된다.
  const initialSql = initialTabs.tabs.find((x) => x.id === initialTabs.activeId)?.sql ?? DEFAULT_SQL;
  const sqlRef = useRef<string>(initialSql);
  const [sql, setSql] = useState<string>(initialSql);
  const [editorDoc, setEditorDoc] = useState<EditorDoc>({ text: initialSql, rev: 0 });
  const sqlTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const cancelSqlCommit = () => {
    if (sqlTimer.current) clearTimeout(sqlTimer.current);
    sqlTimer.current = null;
  };

  // 에디터 입력: ref 는 즉시, 렌더용 상태는 디바운스
  const handleSqlChange = useCallback((text: string) => {
    sqlRef.current = text;
    if (sqlTimer.current) clearTimeout(sqlTimer.current);
    sqlTimer.current = setTimeout(() => {
      sqlTimer.current = null;
      setSql(sqlRef.current);
    }, SQL_COMMIT_DELAY);
  }, []);

  // 대기 중인 입력을 렌더용 상태에 즉시 반영
  const flushSql = () => {
    cancelSqlCommit();
    setSql(sqlRef.current);
  };

  // 에디터 내용을 바깥에서 교체
  const replaceSql = (text: string) => {
    cancelSqlCommit();
    sqlRef.current = text;
    setSql(text);
    setEditorDoc((d) => ({ text, rev: d.rev + 1 }));
  };

  // 에디터 내용의 [start, end) 범위만 바깥에서 교체 (선택 영역 포맷팅)
  const replaceSqlRange = (start: number, end: number, text: string) => {
    cancelSqlCommit();
    const full = sqlRef.current.slice(0, start) + text + sqlRef.current.slice(end);
    sqlRef.current = full;
    setSql(full);
    setEditorDoc((d) => ({ text: full, rev: d.rev + 1, edit: { start, end, text } }));
  };

  useEffect(() => cancelSqlCommit, []);

  const [isRunning, setIsRunning] = useState<boolean>(false);
  /** 실행으로 새 조회 결과를 받을 때마다 증가 (하단 패널을 결과 그리드로 전환하는 신호) */
  const [resultSeq, setResultSeq] = useState(0);
  // 멀티 DB 실행 결과 (DB 별 결과 그리드로 표시)
  const [multiRun, setMultiRun] = useState<MultiDbRun | null>(null);
  // 현재 접속의 기본 스키마: undefined = 조회 중, null = 알 수 없음
  const [currentSchema, setCurrentSchema] = useState<string | null | undefined>(undefined);
  const [queryResult, setQueryResult] = useState<QueryResult | null>(null);

  // 셀 인라인 편집 dirty state: `${rowIdx}_${colName}` => { original, current }
  const [dirtyCells, setDirtyCells] = useState<Record<string, { original: DataValue; current: DataValue }>>({});

  // 우측 패널 상태 및 선택된 셀 데이터
  const [isRightPanelOpen, setIsRightPanelOpen] = useState<boolean>(true);
  const [selectedCellData, setSelectedCellData] = useState<SelectedCell | null>(null);

  // Apply SQL 역생성 상태
  const [applySql, setApplySql] = useState<string | null>(null);
  const [applyError, setApplyError] = useState<string | null>(null);

  // 모달 상태들
  const [variableModal, setVariableModal] = useState<{ isOpen: boolean; variables: string[] }>({
    isOpen: false,
    variables: [],
  });

  const [applyModalOpen, setApplyModalOpen] = useState<boolean>(false);
  /** 멀티 DB 탭의 대상 DB 선택 창 */
  const [targetPickerOpen, setTargetPickerOpen] = useState<boolean>(false);

  // 패널 크기 (px)
  const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v));
  const [sidebarW, setSidebarW] = useState<number>(256);
  const [rightW, setRightW] = useState<number>(320);
  const [bottomH, setBottomH] = useState<number>(256);
  const dragStart = useRef({ sidebarW: 256, rightW: 320, bottomH: 256 });

  // Data Source 생성/수정 모달
  const [dsModal, setDsModal] = useState<{ isOpen: boolean; editing: ConnectionProfile | null }>({
    isOpen: false,
    editing: null,
  });

  const handleSaveDataSource = async (input: DataSourceInput, id: string | null): Promise<ConnectionProfile | string> => {
    try {
      const res = await fetch(id ? `/api/connections/${id}` : '/api/connections', {
        method: id ? 'PUT' : 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(input),
      });
      if (!res.ok) return (await res.text()) || t('ds.errSave', { status: res.status });
      const saved: ConnectionProfile = await res.json();
      setConnections((prev) => (id ? prev.map((c) => (c.id === saved.id ? saved : c)) : [...prev, saved]));
      if (!id) selectConnection(saved);
      else if (currentConnection?.id === id) setCurrentConnection(saved);
      fetch('/api/connection-groups').then((r) => (r.ok ? r.json() : null)).then((g) => g && setConnectionGroups(g)).catch(() => undefined);
      return saved;
    } catch (err) {
      return String(err);
    }
  };

  // 서버의 접속 목록을 다시 읽는다 (가져오기 등). 현재 접속이 사라졌으면 첫 접속으로.
  const reloadConnections = async () => {
    try {
      const res = await fetch('/api/connections');
      if (!res.ok) return;
      const list: ConnectionProfile[] = await res.json();
      setConnections(list);
      // 현재 접속은 최신 프로필로 갱신 (그룹 등), 사라졌으면 첫 접속으로
      setCurrentConnection(list.find((c) => c.id === currentConnection?.id) ?? list[0] ?? null);
      const g = await fetch('/api/connection-groups');
      if (g.ok) setConnectionGroups(await g.json());
    } catch (err) {
      console.error('Failed to reload connections:', err);
    }
  };

  // 그룹 순서와 접속의 그룹/순서 저장 (드래그앤드롭, 그룹 이름 변경/삭제)
  const saveLayout = async (groups: string[], items: LayoutItem[]) => {
    // 화면을 먼저 바꿔 드래그 반응을 즉시 보여 주고, 서버 결과로 다시 맞춘다
    const order = new Map(items.map((it, i) => [it.id, i]));
    setConnectionGroups(groups);
    setConnections((prev) =>
      [...prev]
        .map((c) => {
          const it = items.find((x) => x.id === c.id);
          return it ? { ...c, group: it.group } : c;
        })
        .sort((a, b) => (order.get(a.id) ?? 1e9) - (order.get(b.id) ?? 1e9)),
    );
    try {
      const res = await fetch('/api/connections/layout', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ groups, items }),
      });
      if (res.ok) setConnectionGroups(await res.json());
    } finally {
      reloadConnections();
    }
  };

  // 캐시 대상 스키마만 바꿔서 접속 프로필 저장 (오류 메시지 또는 null)
  const saveCacheSchemas = async (list: string[]): Promise<string | null> => {
    if (!currentConnection) return null;
    const lv = currentConnection.environment.level;
    const res = await handleSaveDataSource(
      {
        name: currentConnection.name,
        level: typeof lv === 'string' ? lv : lv.custom,
        connection_url: currentConnection.connection_url,
        read_only: currentConnection.read_only,
        cache_schemas: list,
        group: currentConnection.group ?? '',
        shared_cache: currentConnection.shared_cache ?? '',
        pool_max: currentConnection.pool_max ?? null,
        pool_idle_secs: currentConnection.pool_idle_secs ?? null,
        manual_commit: !!currentConnection.manual_commit,
      },
      currentConnection.id,
    );
    return typeof res === 'string' ? res : null;
  };

  const handleDeleteDataSource = async (id: string) => {
    const res = await fetch(`/api/connections/${id}`, { method: 'DELETE' });
    if (!res.ok) return;
    const rest = connections.filter((c) => c.id !== id);
    setConnections(rest);

    // 접속을 삭제해도 탭(SQL)은 유지하고 접속만 해제한다
    // 그 접속의 수동 커밋 세션은 서버가 닫는다 (커밋하지 않은 변경은 롤백)
    const base = syncedTabs().map((x) => {
      // 멀티 탭: 삭제된 접속의 세션은 서버가 닫았으므로 대기 표시만 지운다 (대상 목록에서는 보이지 않게 된다)
      if (x.kind === 'multi') return id in x.multiTxPending ? mergeMultiPending(x, { [id]: false }) : x;
      return x.connectionId === id ? { ...x, connectionId: null, txPending: false } : x;
    });
    if (currentConnection?.id === id) selectConnection(rest[0] ?? null, base);
    else setTabs(base);
  };

  // 접속 테스트: 기존 execute API로 경량 쿼리 실행
  const handleTestDataSource = async (kind: DatabaseKind, url: string): Promise<string | null> => {
    const sql = kind === 'oracle' ? 'SELECT 1 FROM DUAL' : 'SELECT 1';
    try {
      const res = await fetch('/api/query/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        // 접속 테스트는 커넥션 풀을 거치지 않고 실제로 새로 연결해 본다
        body: JSON.stringify({ targets: [{ id: 'test', kind, connection_url: url, sql }], no_pool: true }),
      });
      if (!res.ok) return t('ds.errServer', { status: res.status });
      const data = await res.json();
      const o = data.outcomes?.[0];
      return o?.success ? null : o?.error ?? t('ds.errUnknown');
    } catch (err) {
      return String(err);
    }
  };

  // 초기 접속 프로필 로드
  useEffect(() => {
    fetch('/api/connections')
      .then((res) => res.json())
      .then((data: ConnectionProfile[]) => {
        setConnections(data);
        if (data.length > 0) {
          const wanted = initialTabs.tabs.find((x) => x.id === initialTabs.activeId)?.connectionId;
          const chosen = data.find((c) => c.id === wanted) ?? data[0];
          setCurrentConnection(chosen);
          // 접속이 없거나 삭제된 접속의 활성 탭은 선택된 접속에 연결
          setTabs((prev) =>
            prev.map((x) => (x.id === initialTabs.activeId && !data.some((c) => c.id === x.connectionId) ? { ...x, connectionId: chosen.id } : x)),
          );
        }
      })
      .catch((err) => console.error('Failed to load connections:', err));
    fetch('/api/connection-groups')
      .then((res) => (res.ok ? res.json() : []))
      .then((g: string[]) => setConnectionGroups(g))
      .catch(() => undefined);
  }, []);

  // 접속이 바뀌면 그 접속의 기본 스키마를 조회 (쿼리는 매번 새 세션에서 실행되므로 이 값이 실제 실행 스키마)
  useEffect(() => {
    if (!currentConnection) {
      setCurrentSchema(null);
      return;
    }
    const kind = dbKindFromUrl(currentConnection.connection_url);
    if (kind === 'sqlite') {
      setCurrentSchema('main');
      return;
    }
    const sqlText = currentSchemaQuery(kind);
    if (!sqlText) {
      setCurrentSchema(null);
      return;
    }
    setCurrentSchema(undefined);
    const controller = new AbortController();
    fetch('/api/query/execute', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      signal: controller.signal,
      body: JSON.stringify({
        targets: [{ id: currentConnection.id, kind, connection_url: currentConnection.connection_url, sql: sqlText }],
      }),
    })
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => {
        const o = d?.outcomes?.[0];
        const v = o?.success ? o.data?.rows?.[0]?.values?.[0] : null;
        setCurrentSchema(v && v.type !== 'Null' ? String(v.value) : null);
      })
      .catch((err) => {
        if ((err as { name?: string })?.name !== 'AbortError') setCurrentSchema(null);
      });
    return () => controller.abort();
  }, [currentConnection?.id, currentConnection?.connection_url]);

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

  // SQL 포맷팅. 선택 영역이 있으면 그 영역만 포맷팅한다
  const handleFormat = async () => {
    const full = sqlRef.current;
    const { selectedText, start, end } = selectionRef.current;
    const ranged =
      !!selectedText.trim() && start !== undefined && end !== undefined && full.slice(start, end) === selectedText;
    try {
      const res = await fetch('/api/query/format', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          sql: ranged ? selectedText : full,
          kind: currentConnection ? dbKindFromUrl(currentConnection.connection_url) : undefined,
          mode: settings.editor.formatMode,
        }),
      });
      if (!res.ok) return;
      const data = await res.json();
      // 응답을 기다리는 동안 내용이 바뀌었으면 엉뚱한 곳을 덮어쓰지 않도록 버린다
      if (sqlRef.current !== full) return;
      if (ranged) {
        replaceSqlRange(start!, end!, fitSelection(full, start!, selectedText, data.formatted));
      } else {
        replaceSql(data.formatted);
      }
    } catch (err) {
      console.error('Format failed:', err);
    }
  };

  // 변수 바인딩 추출 확인
  const handleCheckVariables = async () => {
    try {
      const res = await fetch('/api/variables/extract', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sql: sqlRef.current }),
      });
      if (res.ok) {
        const data = await res.json();
        if (data.variables && data.variables.length > 0) {
          setVariableModal({ isOpen: true, variables: data.variables });
        } else {
          message.info(t('app.noVariables'));
        }
      }
    } catch (err) {
      console.error('Extract variables failed:', err);
    }
  };

  // ---- 쿼리 실행 (DataGrip 방식): 선택 영역 > 커서가 있는 문장 / 스크립트 전체 / Explain
  const resolveRunText = (mode: RunMode): string => {
    const { selectedText, offset } = selectionRef.current;
    const sql = sqlRef.current;
    if (selectedText.trim()) return selectedText;
    if (mode === 'script') return sql;
    const kind = currentConnection ? dbKindFromUrl(currentConnection.connection_url) : null;
    return statementAtOffset(sql, offset, splitOptionsFor(kind))?.text ?? '';
  };

  const handleRun = async (mode: RunMode = 'statement') => {
    // 멀티 DB 탭은 대상 DB 들에 실행한다
    if (tabs.find((x) => x.id === activeTabId)?.kind === 'multi') {
      await handleRunMultiDb(mode);
      return;
    }
    if (!currentConnection || isRunning) return;
    const text = resolveRunText(mode);
    if (!text.trim()) {
      message.warning(t('app.nothingToRun'));
      return;
    }
    if (mode === 'explain' && !explainPlan(dbKindFromUrl(currentConnection.connection_url), text)) {
      message.warning(t('app.explainUnsupported'));
      return;
    }

    // 변수 바인딩 감지 시 모달 (입력 후 같은 실행을 이어서 수행)
    try {
      const varRes = await fetch('/api/variables/extract', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sql: text }),
      });
      if (varRes.ok) {
        const varData = await varRes.json();
        if (varData.variables && varData.variables.length > 0) {
          pendingRun.current = { mode, text };
          setVariableModal({ isOpen: true, variables: varData.variables });
          return;
        }
      }
    } catch {
      // 변수 검출 실패 시 그대로 실행
    }

    await runResolved(mode, text, {});
  };

  /** 실행한 텍스트의 문서 내 시작 오프셋: 선택 영역 > 커서가 있는 문장 > 처음 나오는 위치. 없으면 null */
  const locateRunText = (text: string, kind: DatabaseKind): number | null => {
    const doc = sqlRef.current;
    const { start, end, offset } = selectionRef.current;
    if (start !== undefined && end !== undefined && doc.slice(start, end) === text) return start;
    const at = statementAtOffset(doc, offset, splitOptionsFor(kind));
    if (at && at.text === text) return at.start;
    const i = doc.indexOf(text);
    return i >= 0 ? i : null;
  };
  /** 앞쪽 공백 길이 (선택 영역이 공백/줄바꿈으로 시작하면 실제 문장 시작에 표시) */
  const leadingSpace = (s: string) => s.length - s.trimStart().length;

  // variables: 변수 바인딩 모달에서 입력한 값 (변수명 → 값)
  const runResolved = async (mode: RunMode, text: string, variables: Record<string, string>) => {
    if (!currentConnection) return;
    const kind: DatabaseKind = dbKindFromUrl(currentConnection.connection_url);

    const split = mode === 'script' ? splitStatements(text, splitOptionsFor(kind)) : null;
    const statements = split
      ? split.map((s) => s.text)
      : mode === 'explain'
        ? [explainPlan(kind, text)?.main ?? text]
        : [text];
    // 오류 마킹 위치: 실행한 텍스트가 문서의 어디서 시작하는지 (찾지 못하면 표시하지 않는다)
    const runBase = locateRunText(text, kind);
    const offsetOf = (i: number): number | undefined =>
      runBase === null ? undefined : runBase + (split ? split[i].start : leadingSpace(text));
    const explainPre = mode === 'explain' ? explainPlan(kind, text)?.pre ?? [] : [];
    if (statements.length === 0) return;

    // 위험 쿼리 확인 (운영 환경 DML, WHERE 없는 UPDATE/DELETE)
    if (mode !== 'explain') {
      const env = currentConnection.environment;
      const envName = typeof env.level === 'string' ? env.level : env.level.custom;
      for (const st of statements) {
        if (settings.exec.warnNoWhere && isUnboundedWrite(st) && !window.confirm(t('app.confirmNoWhere', { sql: preview(st) }))) {
          return;
        }
        if (
          settings.exec.confirmDml &&
          env.require_confirmation_for_dml &&
          isMutating(st) &&
          !window.confirm(t('app.confirmDml', { env: envName, sql: preview(st) }))
        ) {
          return;
        }
      }
    }

    // 수동 커밋 모드: 이 탭의 전용 세션에서 실행한다 (커넥션 풀을 쓰지 않음)
    const runTabId = activeTabId;
    const runTab = tabs.find((x) => x.id === runTabId);
    const txSession = runTab && txModeOf(runTab, currentConnection) === 'manual' ? runTabId : undefined;

    const controller = new AbortController();
    abortRef.current = controller;
    setIsRunning(true);
    // 새 실행: 이전 실행의 오류 표시를 지운다
    setTabRunError(runTabId, null);
    const errors: RunError[] = [];

    try {
      let last: QueryResult | null = null;
      let lastSql = '';
      let lastCursor: string | null = null;
      let ranDdl = false;
      for (let i = 0; i < statements.length; i++) {
        let failure: string | null = null;
        const res = await fetch('/api/query/execute', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          signal: controller.signal,
          body: JSON.stringify({
            targets: [
              {
                id: currentConnection.id,
                kind,
                connection_url: currentConnection.connection_url,
                sql: statements[i],
                pre_statements: explainPre,
                variables,
              },
            ],
            fetch_size: settings.exec.fetchSize > 0 ? settings.exec.fetchSize : undefined,
            tx_session: txSession,
          }),
        });

        if (!res.ok) {
          failure = `HTTP ${res.status}`;
        } else {
          const first = (await res.json()).outcomes?.[0];
          if (typeof first?.tx_pending === 'boolean') setTabTx(runTabId, { txPending: first.tx_pending });
          const executedSql: string = first?.executed_sql ?? statements[i];
          if (first?.success && first.data) {
            last = first.data;
            if (/^\s*(create|alter|drop|truncate|rename|comment)\b/i.test(statements[i])) ranDdl = true;
            // 스크립트에서 이전 문장의 커서는 결과가 버려지므로 닫는다
            if (lastCursor && lastCursor !== first.cursor_id) closeCursor(lastCursor);
            lastCursor = first.cursor_id ?? null;
            lastSql = statements[i];
            lastRun.current = { text: statements[i], variables };
            log({
              kind: 'query',
              sql: executedSql,
              // Console Output 에는 순수 쿼리 수행 시간 (DB 동작 시간)
              ms: dbTimeOf(first.data),
              rows: first.data.total_rows,
              affected: first.data.affected_rows,
            });
          } else {
            failure = first?.error ?? t('ds.errUnknown');
            log({ kind: 'error', sql: executedSql, error: failure ?? '' });
          }
        }

        if (failure) {
          // 팝업 대신 에디터 아래에 표시한다 (스크립트에서 계속 실행하면 오류가 쌓인다)
          errors.push({
            title: mode === 'script' ? t('app.scriptFailedTitle', { i: i + 1, n: statements.length }) : t('app.queryFailedTitle'),
            detail: failure,
            offset: offsetOf(i),
          });
          setTabRunError(runTabId, [...errors]);
          if (mode !== 'script' || settings.exec.scriptStopOnError) break;
        }
      }

      // 스키마가 바뀌었을 수 있으므로 캐시를 백그라운드로 갱신하고 트리를 다시 읽는다
      if (ranDdl) {
        fetch('/api/cache/refresh', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ kind, connection_url: currentConnection.connection_url }),
        })
          .then(() => setCacheVersion((v) => v + 1))
          .catch(() => undefined);
      }

      if (last) {
        // 이전 결과의 커서는 더 이상 필요 없다
        if (fetchInfo.cursorId && fetchInfo.cursorId !== lastCursor) closeCursor(fetchInfo.cursorId);
        setFetchInfo({ cursorId: lastCursor, hasMore: !!lastCursor, loading: false });
        setQueryResult(last);
        // 조회문(컬럼이 있는 결과)을 받으면 하단 패널을 결과 그리드로 전환한다 (콘솔을 보고 있어도)
        if (last.columns.length > 0) setResultSeq((n) => n + 1);
        // 새 결과: JSON View 를 비우고, 그리드가 선택을 유지하면 그 셀의 새 값으로 다시 채운다
        setSelectedCellData(null);
        setDirtyCells({});
        setNewRows([]);
        setDeletedRows(new Set());
        setApplySql(null);
        setApplyError(null);
        setGridContext(null);
        if (mode !== 'explain') loadGridContext(lastSql);
      }
    } catch (err) {
      // 사용자가 취소한 경우(AbortError)는 조용히 종료
      if ((err as { name?: string })?.name !== 'AbortError') {
        console.error('Execute query failed:', err);
        setTabRunError(runTabId, [...errors, { title: t('app.queryFailedTitle'), detail: String(err) }]);
      }
    } finally {
      setIsRunning(false);
      abortRef.current = null;
    }
  };

  // 탭의 실행 오류 표시 (null = 지움)
  const setTabRunError = (id: string, runError: RunError[] | null) =>
    setTabs((prev) => prev.map((x) => (x.id === id && x.runError !== runError ? { ...x, runError } : x)));

  const handleCancel = () => abortRef.current?.abort();

  // ---- 트랜잭션 모드 (탭별). 수동 커밋 탭은 서버의 전용 세션(세션 ID = 탭 ID)을 쓴다.
  const setTabTx = (id: string, patch: Partial<Pick<TabState, 'txMode' | 'txPending'>>) =>
    setTabs((prev) => prev.map((x) => (x.id === id ? { ...x, ...patch } : x)));

  type TxResponse = { open: boolean; pending: boolean; error: string | null };
  const txRequest = async (action: 'commit' | 'rollback' | 'close', body: Record<string, unknown>): Promise<TxResponse> => {
    try {
      const res = await fetch(`/api/tx/${action}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (!res.ok) return { open: true, pending: true, error: `HTTP ${res.status}` };
      return await res.json();
    } catch (err) {
      return { open: true, pending: true, error: String(err) };
    }
  };

  // 커밋/롤백하면 세션의 결과 커서도 닫히므로 더 불러오기를 끈다
  const dropSessionCursor = () => {
    dropBuffer(fetchInfo.cursorId);
    if (fetchInfo.cursorId) setFetchInfo({ cursorId: null, hasMore: false, loading: false });
  };

  // ---- 멀티 DB 탭 수동 커밋: 대상마다 세션(탭 ID::접속 ID)을 따로 연다. DB 사이에 원자적 커밋은 없다.
  /** 대상별 대기 변경 여부를 합쳐 넣고 txPending(하나라도 대기)을 다시 계산 */
  const mergeMultiPending = (x: TabState, patch: Record<string, boolean>): TabState => {
    const multiTxPending = { ...x.multiTxPending, ...patch };
    return { ...x, multiTxPending, txPending: Object.values(multiTxPending).some(Boolean) };
  };
  const setMultiPending = (tabId: string, patch: Record<string, boolean>) =>
    setTabs((prev) => prev.map((x) => (x.id === tabId ? mergeMultiPending(x, patch) : x)));

  /**
   * 멀티 탭 커밋/롤백: 대기 변경이 있는 대상 모두에 보낸다. 일부가 실패하면 그 대상은 대기 상태로 남고 실패 목록을 알린다
   * (이미 커밋된 대상은 되돌릴 수 없다).
   */
  const endMultiTx = async (tab: TabState, action: 'commit' | 'rollback') => {
    const targets = multiTargetsOf(tab).filter((c) => tab.multiTxPending[c.id]);
    if (targets.length === 0) return;
    if (action === 'commit') {
      const guarded = targets.filter((c) => c.environment.require_confirmation_for_dml);
      if (guarded.length > 0) {
        const env = guarded.map((c) => `${c.name} (${envNameOf(c)})`).join(', ');
        if (!window.confirm(t('tx.confirmMultiCommit', { env, n: targets.length }))) return;
      }
    }
    const results = await Promise.all(
      targets.map(async (c) => ({ c, r: await txRequest(action, { session_id: multiSessionId(tab.id, c.id) }) })),
    );
    const failed = results.filter(({ r }) => r.error);
    for (const { c, r } of results) {
      if (r.error) log({ kind: 'error', sql: `-- [${c.name}]\n${action.toUpperCase()}`, error: r.error });
      else log({ kind: 'query', sql: `-- [${c.name}]\n${action.toUpperCase()}` });
    }
    setMultiPending(tab.id, Object.fromEntries(results.map(({ c, r }) => [c.id, r.open && r.pending])));
    if (failed.length > 0) {
      message.error(
        t(action === 'commit' ? 'tx.multiCommitFailed' : 'tx.multiRollbackFailed', {
          names: failed.map(({ c }) => c.name).join(', '),
          ok: results.length - failed.length,
          n: results.length,
        }),
        failed.map(({ c, r }) => `[${c.name}] ${r.error}`).join('\n'),
      );
    }
  };

  /** 멀티 탭을 자동 커밋으로: 대기 변경은 커밋하고 세션을 닫는다. 커밋에 실패한 대상이 있으면 수동 모드를 유지한다 */
  const multiToAuto = async (tab: TabState) => {
    const targets = multiTargetsOf(tab);
    if (tab.txPending) {
      if (!window.confirm(t('tx.confirmAuto'))) return;
      const pendingTargets = targets.filter((c) => tab.multiTxPending[c.id]);
      const guarded = pendingTargets.filter((c) => c.environment.require_confirmation_for_dml);
      if (guarded.length > 0) {
        const env = guarded.map((c) => `${c.name} (${envNameOf(c)})`).join(', ');
        if (!window.confirm(t('tx.confirmMultiCommit', { env, n: pendingTargets.length }))) return;
      }
    }
    const results = await Promise.all(
      targets.map(async (c) => ({
        c,
        r: await txRequest('close', { session_id: multiSessionId(tab.id, c.id), commit: !!tab.multiTxPending[c.id] }),
      })),
    );
    const failed = results.filter(({ r }) => r.error);
    for (const { c, r } of results) {
      if (!tab.multiTxPending[c.id]) continue;
      if (r.error) log({ kind: 'error', sql: `-- [${c.name}]\nCOMMIT`, error: r.error });
      else log({ kind: 'query', sql: `-- [${c.name}]\nCOMMIT` });
    }
    if (failed.length > 0) {
      setMultiPending(tab.id, Object.fromEntries(results.map(({ c, r }) => [c.id, r.open && r.pending])));
      message.error(
        t('tx.multiCommitFailed', { names: failed.map(({ c }) => c.name).join(', '), ok: results.length - failed.length, n: results.length }),
        failed.map(({ c, r }) => `[${c.name}] ${r.error}`).join('\n'),
      );
      return;
    }
    setTabs((prev) => prev.map((x) => (x.id === tab.id ? { ...x, txMode: 'auto', txPending: false, multiTxPending: {} } : x)));
  };

  const endTx = async (action: 'commit' | 'rollback') => {
    const multiTab = tabs.find((x) => x.id === activeTabId && x.kind === 'multi');
    if (multiTab) {
      await endMultiTx(multiTab, action);
      return;
    }
    const id = activeTabId;
    const r = await txRequest(action, { session_id: id });
    dropSessionCursor();
    if (r.error) {
      message.error(t(action === 'commit' ? 'tx.commitFailed' : 'tx.rollbackFailed'), r.error);
      log({ kind: 'error', sql: action.toUpperCase(), error: r.error });
    } else {
      log({ kind: 'query', sql: action.toUpperCase() });
    }
    setTabTx(id, { txPending: r.pending });
  };

  const changeTxMode = async (mode: TxMode) => {
    const tab = tabs.find((x) => x.id === activeTabId);
    if (!tab || txModeOf(tab, currentConnection) === mode) return;
    if (mode === 'manual') {
      setTabTx(tab.id, { txMode: 'manual' });
      return;
    }
    if (tab.kind === 'multi') {
      await multiToAuto(tab);
      return;
    }
    // 자동 커밋으로: 남은 변경은 커밋하고 세션을 닫는다 (커밋이 실패하면 수동 모드 유지)
    if (tab.txPending) {
      if (!window.confirm(t('tx.confirmAuto'))) return;
      const r = await txRequest('close', { session_id: tab.id, commit: true });
      dropSessionCursor();
      if (r.error) {
        message.error(t('tx.commitFailed'), r.error);
        log({ kind: 'error', sql: 'COMMIT', error: r.error });
        setTabTx(tab.id, { txPending: r.pending });
        return;
      }
      log({ kind: 'query', sql: 'COMMIT' });
    } else {
      await txRequest('close', { session_id: tab.id });
      dropSessionCursor();
    }
    setTabTx(tab.id, { txMode: 'auto', txPending: false });
  };

  // 브라우저 활성 알림 (heartbeat): 이 페이지가 가진 수동 커밋 세션을 서버에 알린다.
  // 웹 모드 서버는 일정 시간 알림이 없는 세션을 비활성 브라우저의 것으로 보고 강제 종료(롤백)한다.
  // 응답(열린 세션 → 대기 변경 여부)으로 새로고침 후 표시를 복원하고, 강제 종료된 세션을 알아낸다.
  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  useEffect(() => {
    const clientId = `page-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
    let stopped = false;
    const beat = () => {
      // 일반 탭은 탭 ID, 멀티 탭은 대상별 세션 ID (탭 ID::접속 ID)
      const sent = tabsRef.current.map((x) => ({
        id: x.id,
        targets: x.kind === 'multi' ? x.multiTargets : null,
      }));
      const ids = sent.flatMap((s) => (s.targets ? s.targets.map((c) => multiSessionId(s.id, c)) : [s.id]));
      fetch('/api/tx/heartbeat', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ client_id: clientId, session_ids: ids }),
      })
        .then((r) => (r.ok ? r.json() : null))
        .then((m: Record<string, boolean> | null) => {
          if (!m || stopped) return;
          const sentOf = (id: string) => sent.find((s) => s.id === id);
          const closed = tabsRef.current.filter((x) => {
            const s = sentOf(x.id);
            if (!s || !x.txPending) return false;
            return s.targets ? s.targets.some((c) => x.multiTxPending[c] && !(multiSessionId(x.id, c) in m)) : !(x.id in m);
          });
          if (closed.length > 0) message.warning(t('tx.sessionClosed', { names: closed.map((x) => x.name).join(', ') }));
          setTabs((prev) =>
            prev.map((x) => {
              const s = sentOf(x.id);
              if (!s) return x;
              if (s.targets) {
                const map = Object.fromEntries(s.targets.map((c) => [c, m[multiSessionId(x.id, c)] ?? false]));
                const pending = Object.values(map).some(Boolean);
                const same = x.txPending === pending && s.targets.every((c) => !!x.multiTxPending[c] === map[c]);
                return same ? x : { ...x, multiTxPending: map, txPending: pending };
              }
              const pending = m[x.id] ?? false;
              return x.txPending === pending ? x : { ...x, txPending: pending };
            }),
          );
        })
        .catch(() => undefined);
    };
    beat();
    const timer = setInterval(beat, 15_000);
    // 숨겨졌던 탭이 다시 보이면 바로 알린다 (숨긴 탭은 타이머가 느려진다)
    const onVisible = () => {
      if (document.visibilityState === 'visible') beat();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      stopped = true;
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []);

  // ---- 결과 커서 읽기와 미리 읽기 버퍼
  // 화면에 다음 청크가 필요해지기 전에 한 청크를 미리 읽어 둔다(prefetch). 스크롤/키로 끝에 닿으면
  // 버퍼의 행을 바로 붙이고 그다음 청크를 다시 미리 읽는다.
  // 서버 커서는 순서대로 읽어야 하므로 같은 커서의 요청은 앞 요청이 끝난 뒤에 보낸다(chain).
  type FetchChunk = { rows: { values: DataValue[] }[]; done: boolean; error: string | null };
  const cursorChain = useRef(new Map<string, Promise<unknown>>());
  const prefetched = useRef(new Map<string, Promise<FetchChunk>>());
  const requestChunk = (cursorId: string, count: number | null): Promise<FetchChunk> => {
    const prev = cursorChain.current.get(cursorId) ?? Promise.resolve();
    const next = prev
      .catch(() => undefined)
      .then(async () => {
        const res = await fetch('/api/query/fetch', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ cursor_id: cursorId, count }),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return (await res.json()) as FetchChunk;
      });
    cursorChain.current.set(cursorId, next);
    return next;
  };
  const dropBuffer = (cursorId: string | null) => {
    if (!cursorId) return;
    prefetched.current.delete(cursorId);
    cursorChain.current.delete(cursorId);
  };

  // 서버 커서 정리 (실패해도 무시: 서버가 유휴 시간 후 자동 정리)
  const closeCursor = (id: string | null) => {
    if (!id) return;
    dropBuffer(id);
    fetch('/api/query/close-cursor', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ cursor_id: id }),
    }).catch(() => undefined);
  };

  // 다음 청크 가져오기. all=true 이면 남은 행 전부.
  const activeTabIdRef = useRef(activeTabId);
  activeTabIdRef.current = activeTabId;
  const fetchMore = async (all = false) => {
    const info = fetchInfo;
    if (!info.cursorId || info.loading || !queryResult) return;
    const tabId = activeTabId;
    const size = settings.exec.fetchSize;
    const cursor = info.cursorId;
    setFetchInfo({ ...info, loading: true });

    try {
      // 미리 읽어 둔 청크가 있으면 그것부터 쓴다 (이미 도착했으면 기다리지 않음)
      const buffered = prefetched.current.get(cursor);
      prefetched.current.delete(cursor);
      let data: FetchChunk | null = buffered ? await buffered.catch(() => null) : null;
      if (!data) {
        data = await requestChunk(cursor, all || size <= 0 ? null : size);
      } else if (all && !data.done && !data.error) {
        // 전부 가져오기: 버퍼 + 남은 행 전부
        const rest = await requestChunk(cursor, null);
        data = { rows: [...data.rows, ...rest.rows], done: rest.done, error: rest.error };
      }
      const newRows = data.rows;

      if (data.error) {
        log({ kind: 'error', sql: '', error: data.error });
        message.error(t('app.fetchFailedTitle'), data.error);
      }
      const hasMore = !data.done;
      const cursorId = hasMore ? info.cursorId : null;

      if (activeTabIdRef.current === tabId) {
        setQueryResult((prev) =>
          prev ? { ...prev, rows: [...prev.rows, ...newRows], total_rows: prev.rows.length + newRows.length } : prev,
        );
        setFetchInfo({ cursorId, hasMore, loading: false });
        if (newRows.length > 0) {
          log({ kind: 'fetch', sql: '', rows: newRows.length, total: queryResult.rows.length + newRows.length });
        }
      } else {
        // 가져오는 동안 다른 탭으로 전환했다면 원래 탭의 보관 상태에 반영
        setTabs((prev) =>
          prev.map((x) =>
            x.id === tabId && x.result
              ? {
                  ...x,
                  result: { ...x.result, rows: [...x.result.rows, ...newRows], total_rows: x.result.rows.length + newRows.length },
                  cursorId,
                  hasMore,
                }
              : x,
          ),
        );
      }
    } catch (err) {
      if (activeTabIdRef.current === tabId) setFetchInfo({ ...info, loading: false });
      console.error('Fetch more failed:', err);
    }
  };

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

  // ---------------------------------------------------------------- 콘솔 탭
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

  const perConnection = settings.editor.tabScope === 'perConnection';
  // 접속 변경 직후(리렌더 전)에 같은 호출이 다시 들어와도 중복 처리되지 않도록 즉시 갱신하는 ref
  const currentConnRef = useRef<ConnectionProfile | null>(currentConnection);
  currentConnRef.current = currentConnection;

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
      const res = await fetch('/api/schema/routine-source', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, ...r }),
      });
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
        if (window.confirm(t('app.routineCacheDiffers', { name: `${r.schema}.${r.name}` }))) {
          const up = await fetch('/api/schema/routine-cache-update', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, ...r }),
          })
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
  const selectConnection = (conn: ConnectionProfile | null, base: TabState[] = syncedTabs()) => {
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
        if (!window.confirm(t('tx.confirmSwitchConn', { name: conn.name }))) return;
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
  const closeTabs = (ids: string[]) => {
    const closing: TabState[] = [];
    for (const id of ids) {
      const target = tabs.find((x) => x.id === id);
      if (!target) continue;
      const isActive = id === activeTabId;
      const hasPending = isActive
        ? pendingCount > 0
        : Object.keys(target.dirtyCells).length + target.newRows.length + target.deletedRows.length > 0;
      if (hasPending && !window.confirm(t('tab.confirmClose', { name: target.name }))) continue;
      if (target.txPending && !window.confirm(t('tx.confirmCloseTab', { name: target.name }))) continue;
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
  const persistNowRef = useRef(persistNow);
  persistNowRef.current = persistNow;
  useEffect(() => {
    const timer = setTimeout(() => persistNowRef.current(), 300);
    return () => clearTimeout(timer);
  }, [tabs, activeTabId, sql, currentConnection]);
  // 커넥션 풀 상태 (상태 표시줄): 접속이 바뀌거나 실행이 끝날 때 갱신.
  // 유휴 연결이 시간이 지나 닫히는 것도 보이도록 주기적으로도 다시 읽는다.
  const [poolTick, setPoolTick] = useState(0);
  useEffect(() => {
    if (!currentConnection || isRunning) return;
    let alive = true;
    const load = () =>
      fetch('/api/pool/status', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ connection_url: currentConnection.connection_url }),
      })
        .then((r) => (r.ok ? (r.json() as Promise<PoolStatus>) : null))
        .then((p) => alive && setPoolStatus(p))
        .catch(() => alive && setPoolStatus(null));
    load();
    const timer = setInterval(load, 10_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [currentConnection?.connection_url, isRunning, queryResult, poolTick]);

  // 접속 상태 (상태 표시줄/사이드바 인디케이터): 풀 연결이나 수동 커밋 세션이 하나라도 열려 있으면 접속됨
  const connState: ConnState = !currentConnection
    ? 'none'
    : poolStatus && openConnectionsOf(poolStatus) > 0
      ? 'connected'
      : isRunning
        ? 'connecting'
        : 'disconnected';

  // 접속 끊기: 풀 연결, 수동 커밋 세션, 결과 커서를 닫는다. 다음 실행 때 다시 연결한다.
  // 커밋하지 않은 변경이 있거나 실행 중인 세션이 있으면 확인을 받고 강제로 끊는다 (변경은 롤백).
  const disconnectConnection = async (conn: ConnectionProfile) => {
    type DisconnectResponse = { disconnected: boolean; pending_sessions: string[]; busy_sessions: string[]; closed_sessions: string[] };
    const request = async (force: boolean): Promise<DisconnectResponse | null> => {
      try {
        const res = await fetch('/api/pool/disconnect', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ connection_url: conn.connection_url, force }),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return (await res.json()) as DisconnectResponse;
      } catch (err) {
        message.error(t('conn.disconnectFailed', { name: conn.name }), String(err));
        return null;
      }
    };
    let r = await request(false);
    if (!r) return;
    if (!r.disconnected) {
      const ids = [...r.pending_sessions, ...r.busy_sessions];
      const owners = ids.map(tabIdOfSession);
      const names = tabsRef.current.filter((x) => owners.includes(x.id)).map((x) => x.name);
      const env = typeof conn.environment.level === 'string' ? conn.environment.level.toUpperCase() : conn.environment.level.custom;
      if (!window.confirm(t('conn.confirmDisconnect', { name: conn.name, env, tabs: names.join(', ') || ids.join(', ') }))) return;
      r = await request(true);
      if (!r || !r.disconnected) return;
    }
    const closed = r.closed_sessions;
    if (closed.length > 0)
      setTabs((prev) =>
        prev.map((x) => {
          if (x.kind === 'multi') {
            const gone = x.multiTargets.filter((c) => closed.includes(multiSessionId(x.id, c)));
            return gone.length > 0 ? mergeMultiPending(x, Object.fromEntries(gone.map((c) => [c, false]))) : x;
          }
          return closed.includes(x.id) && x.txPending ? { ...x, txPending: false } : x;
        }),
      );
    // 이 접속의 결과 커서도 닫혔으므로 더 불러오기를 끈다
    if (currentConnection?.connection_url === conn.connection_url) dropSessionCursor();
    log({ kind: 'query', sql: `-- ${t('conn.disconnected', { name: conn.name })}` });
    setPoolTick((n) => n + 1);
  };

  // 입력 디바운스 중에 창을 닫아도 마지막 입력을 잃지 않도록
  // (데스크톱 앱 종료 시 서버로 보내기 직전에도 최신 탭 상태를 반영)
  useEffect(() => onBeforeFlush(() => persistNowRef.current()), []);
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
      case 'runScript': handleRun('script'); break;
      case 'explain': handleRun('explain'); break;
      case 'cancel': handleCancel(); break;
      case 'format': handleFormat(); break;
      case 'settings': setSettingsOpen(true); break;
      case 'switchTab': setSwitcherOpen(true); break;
      case 'newTab': addTab(); break;
      case 'closeTab': closeTab(activeTabId); break;
      default: break; // duplicateLine / deleteLine 은 에디터가 직접 처리
    }
  };
  const handleActionRef = useRef(handleAction);
  handleActionRef.current = handleAction;

  // 에디터 밖(그리드 등)에서도 전역 단축키 동작. 에디터 안에서는 Monaco 가 처리하므로 중복 실행 방지.
  useEffect(() => {
    const globalActions: ActionId[] = ['settings', 'switchTab', 'newTab', 'closeTab'];
    const onKey = (e: KeyboardEvent) => {
      if ((e.target as HTMLElement | null)?.closest?.('.monaco-editor')) return;
      const combo = comboFromEvent(e);
      if (!combo) return;
      const id = globalActions.find((a) => settings.keymap[a] === combo);
      if (id) {
        e.preventDefault();
        handleActionRef.current(id);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [settings.keymap]);

  // ---- 멀티 DB 탭: 대상 DB 들에 같은 SQL 을 병렬로 실행한다 (자동 커밋, 커넥션 풀 사용)
  const multiTargetsOf = (tab: TabState | undefined): ConnectionProfile[] =>
    (tab?.multiTargets ?? []).map((id) => connections.find((c) => c.id === id)).filter((c): c is ConnectionProfile => !!c);

  const handleRunMultiDb = async (mode: RunMode) => {
    if (isRunning) return;
    const tab = tabs.find((x) => x.id === activeTabId);
    if (mode === 'explain') {
      message.warning(t('multi.explainUnsupported'));
      return;
    }
    const targets = multiTargetsOf(tab);
    if (targets.length === 0) {
      message.warning(t('multi.noTargets'));
      setTargetPickerOpen(true);
      return;
    }
    const { selectedText } = selectionRef.current;
    const text = selectedText.trim()
      ? selectedText
      : mode === 'script'
        ? sqlRef.current
        : statementAtOffset(sqlRef.current, selectionRef.current.offset, splitOptionsFor(dbKindFromUrl(targets[0].connection_url)))?.text ?? '';
    if (!text.trim()) {
      message.warning(t('app.nothingToRun'));
      return;
    }

    // 대상별 실행 문장 (스크립트는 대상 DB 의 문법으로 나눈다)
    const plans = targets.map((c) => ({
      c,
      statements: mode === 'script' ? splitStatements(text, splitOptionsFor(dbKindFromUrl(c.connection_url))).map((s) => s.text) : [text],
    }));

    // 위험 쿼리 확인: WHERE 없는 UPDATE/DELETE, 확인이 필요한 환경(운영 등)의 DML
    const allStatements = [...new Set(plans.flatMap((p) => p.statements))];
    if (settings.exec.warnNoWhere) {
      for (const st of allStatements) {
        if (isUnboundedWrite(st) && !window.confirm(t('app.confirmNoWhere', { sql: preview(st) }))) return;
      }
    }
    if (settings.exec.confirmDml) {
      const guarded = plans.filter((p) => p.c.environment.require_confirmation_for_dml && p.statements.some(isMutating));
      if (guarded.length > 0) {
        const env = guarded
          .map((p) => `${p.c.name} (${typeof p.c.environment.level === 'string' ? p.c.environment.level : p.c.environment.level.custom})`)
          .join(', ');
        const st = guarded[0].statements.find(isMutating) ?? text;
        if (!window.confirm(t('app.confirmDml', { env, sql: preview(st) }))) return;
      }
    }

    // 수동 커밋: 대상마다 전용 세션에서 실행한다 (서버 세션은 접속 하나에만 묶이므로 대상별로 따로 요청)
    const manual = !!tab && txModeOf(tab, null) === 'manual';
    const tabId = activeTabId;

    const controller = new AbortController();
    abortRef.current = controller;
    setIsRunning(true);
    type Outcome = {
      target_id: string;
      success: boolean;
      data?: QueryResult | null;
      error?: string | null;
      executed_sql?: string;
      tx_pending?: boolean | null;
    };
    const post = (body: unknown) =>
      fetch('/api/query/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        signal: controller.signal,
        body: JSON.stringify(body),
      });
    const targetDto = (c: ConnectionProfile, sql: string) => ({
      id: c.id,
      kind: dbKindFromUrl(c.connection_url),
      connection_url: c.connection_url,
      sql,
    });
    /** 한 차례 실행: 대상 ID 별 응답 (HTTP 오류면 error 만 채운다) */
    const runBatch = async (batch: { c: ConnectionProfile; sql: string }[]): Promise<Map<string, Outcome>> => {
      const out = new Map<string, Outcome>();
      const fail = (id: string, error: string): Outcome => ({ target_id: id, success: false, error });
      if (manual) {
        await Promise.all(
          batch.map(async ({ c, sql }) => {
            const res = await post({ targets: [targetDto(c, sql)], tx_session: multiSessionId(tabId, c.id) });
            const o: Outcome | undefined = res.ok ? (await res.json()).outcomes?.[0] : undefined;
            out.set(c.id, o ? { ...o, target_id: c.id } : fail(c.id, res.ok ? t('ds.errUnknown') : `HTTP ${res.status}`));
          }),
        );
        const pending = Object.fromEntries(
          [...out.values()].filter((o) => typeof o.tx_pending === 'boolean').map((o) => [o.target_id, !!o.tx_pending]),
        );
        if (Object.keys(pending).length > 0) setMultiPending(tabId, pending);
        return out;
      }
      const res = await post({ targets: batch.map(({ c, sql }) => targetDto(c, sql)) });
      const outcomes: Outcome[] = res.ok ? (await res.json()).outcomes ?? [] : [];
      for (const { c } of batch) {
        out.set(c.id, outcomes.find((x) => x.target_id === c.id) ?? fail(c.id, res.ok ? t('ds.errUnknown') : `HTTP ${res.status}`));
      }
      return out;
    };
    // 대상별 마지막 결과 (실행하지 못한 대상은 실패)
    const final = new Map<string, { data: QueryResult | null; error: string | null }>();
    const ddlDone = new Set<string>();
    try {
      const rounds = Math.max(...plans.map((p) => p.statements.length));
      const stopped = new Set<string>();
      for (let i = 0; i < rounds; i++) {
        const batch = plans.filter((p) => i < p.statements.length && !stopped.has(p.c.id));
        if (batch.length === 0) break;
        const outcomes = await runBatch(batch.map((p) => ({ c: p.c, sql: p.statements[i] })));
        for (const p of batch) {
          const o = outcomes.get(p.c.id);
          const ok = !!o?.success && !!o.data;
          const executed = `-- [${p.c.name}]\n${o?.executed_sql ?? p.statements[i]}`;
          if (ok) {
            final.set(p.c.id, { data: o!.data!, error: null });
            log({ kind: 'query', sql: executed, ms: dbTimeOf(o!.data!), rows: o!.data!.total_rows, affected: o!.data!.affected_rows });
            if (/^\s*(create|alter|drop|truncate|rename|comment)\b/i.test(p.statements[i])) ddlDone.add(p.c.id);
          } else {
            const error = o?.error ?? t('ds.errUnknown');
            final.set(p.c.id, { data: null, error });
            log({ kind: 'error', sql: executed, error });
            if (mode !== 'script' || settings.exec.scriptStopOnError) stopped.add(p.c.id);
          }
        }
      }

      // 대상 순서대로 (결과가 없는 대상은 실패로 표시)
      const results: MultiDbResult[] = targets.map((c) => {
        const r = final.get(c.id);
        return {
          connectionId: c.id,
          connectionName: c.name,
          color: c.environment.primary_color,
          success: !!r?.data,
          data: r?.data ?? null,
          error: r?.data ? null : r?.error ?? t('ds.errUnknown'),
        };
      });
      setMultiRun({ sql: text, time: new Date().toLocaleTimeString(), results });

      // DDL 이면 성공한 대상의 캐시를 갱신 (공용 캐시를 쓰는 대상은 그 공용 영역이 갱신된다)
      if (ddlDone.size > 0) {
        Promise.all(
          targets
            .filter((c) => ddlDone.has(c.id))
            .map((c) =>
              fetch('/api/cache/refresh', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ kind: dbKindFromUrl(c.connection_url), connection_url: c.connection_url }),
              }).catch(() => undefined),
            ),
        ).then(() => setCacheVersion((v) => v + 1));
      }
    } catch (err) {
      // 사용자가 취소한 경우(AbortError)는 조용히 종료
      if ((err as { name?: string })?.name !== 'AbortError') message.error(t('app.queryFailedTitle'), String(err));
    } finally {
      setIsRunning(false);
      abortRef.current = null;
    }
  };

  // 멀티 DB 탭의 대상 변경. 커밋하지 않은 변경이 있으면 막는다 (먼저 커밋/롤백)
  const editMultiTargets = () => {
    if (tabs.find((x) => x.id === activeTabId)?.txPending) {
      message.warning(t('multi.pendingBlocksTargets'));
      return;
    }
    setTargetPickerOpen(true);
  };
  const setMultiTargets = (ids: string[]) => {
    const tab = tabs.find((x) => x.id === activeTabId);
    if (!tab) return;
    if (tab.txPending) {
      message.warning(t('multi.pendingBlocksTargets'));
      return;
    }
    // 빠진 대상의 수동 커밋 세션은 닫는다 (대기 변경이 없으므로 잃는 것이 없다)
    for (const c of tab.multiTargets.filter((c) => !ids.includes(c))) void txRequest('close', { session_id: multiSessionId(tab.id, c) });
    setTabs((prev) => prev.map((x) => (x.id === tab.id ? { ...x, multiTargets: ids, multiTxPending: {} } : x)));
  };
  // 멀티 DB 결과 보기 방식 (탭별). BottomPanel 이 memo 이므로 고정 참조
  const activeTabIdForView = useRef(activeTabId);
  activeTabIdForView.current = activeTabId;
  const handleMultiViewChange = useCallback(
    (view: MultiView) => setTabs((prev) => prev.map((x) => (x.id === activeTabIdForView.current ? { ...x, multiView: view } : x))),
    [],
  );

  // 결과를 만든 SQL 이 단일 테이블 SELECT 인지, PK 는 무엇인지 서버에 문의
  const loadGridContext = async (sqlText: string) => {
    if (!currentConnection) return;
    try {
      const res = await fetch('/api/grid/context', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          sql: sqlText,
          kind: dbKindFromUrl(currentConnection.connection_url),
          connection_url: currentConnection.connection_url,
        }),
      });
      if (res.ok) setGridContext(await res.json());
    } catch {
      setGridContext(null);
    }
  };

  // 그리드 셀 변경 핸들러
  const handleCellChange = useStableCallback((rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => {
    const key = `${rowIndex}_${colName}`;
    const nextDirty = { ...dirtyCells };
    if (valuesEqual(originalVal, newVal)) delete nextDirty[key]; // 원래 값으로 되돌리면 변경 대상에서 제외
    else nextDirty[key] = { original: originalVal, current: newVal };
    setDirtyCells(nextDirty);

    // 변경된 셀을 우측 패널의 선택값으로도 동기화
    setSelectedCellData((prev) =>
      prev
        ? { colName, value: newVal, record: prev.record.map((f) => (f.name === colName ? { ...f, value: newVal } : f)) }
        : prev,
    );
  });

  // 셀 클릭 시 우측 패널(JSON View / Script)과 실시간 연동
  const handleSelectCell = useStableCallback((colName: string, value: DataValue, record: RecordField[], refresh?: boolean) => {
    setSelectedCellData({ colName, value, record });
    // 새 결과로 같은 셀을 다시 알린 경우에는 닫아 둔 패널을 열지 않는다
    if (!refresh && !isRightPanelOpen) {
      setIsRightPanelOpen(true);
    }
  });

  // 대기 중인 변경(DELETE → UPDATE → INSERT 순)을 diff 로 변환
  // WHERE 는 PK, PK 를 모르면 행 전체의 원본 값(Json/Bytes 제외)
  const buildDiffs = (): { diffs: RowDiff[]; error: string | null } => {
    if (!queryResult || !gridContext?.table) return { diffs: [], error: t('app.notEditable') };

    const cols = queryResult.columns;
    const colIndex = (name: string) => cols.findIndex((c) => c.name.toLowerCase() === name.toLowerCase());
    const pkNames = gridContext.primary_keys.map((pk) => cols[colIndex(pk)]?.name).filter(Boolean) as string[];
    const pkComplete = gridContext.primary_keys.length > 0 && pkNames.length === gridContext.primary_keys.length;
    // 키 컬럼이 있는 테이블인데 결과에 일부만 있으면 행을 특정할 수 없다
    if (gridContext.primary_keys.length > 0 && !pkComplete) {
      return { diffs: [], error: t('grid.keyMissing', { keys: gridContext.primary_keys.filter((pk) => colIndex(pk) < 0).join(', ') }) };
    }

    const keyOf = (original: DataValue[]): Record<string, DataValue> | null => {
      const keyCols = pkComplete
        ? pkNames
        : cols.filter((_, i) => original[i].type !== 'Json' && original[i].type !== 'Bytes').map((c) => c.name);
      if (keyCols.length === 0) return null;
      return Object.fromEntries(keyCols.map((n) => [n, original[colIndex(n)]]));
    };

    const base = { table_name: gridContext.table, schema_name: gridContext.schema ?? undefined };
    const diffs: RowDiff[] = [];

    // DELETE
    for (const row of [...deletedRows].sort((x, y) => x - y)) {
      const original = queryResult.rows[row]?.values;
      if (!original) continue;
      const pk = keyOf(original);
      if (!pk) return { diffs: [], error: t('app.notEditable') };
      diffs.push({ ...base, action: 'Delete', primary_keys: pk, changed_cells: [], insert_values: {} });
    }

    // UPDATE (삭제 예정 행의 수정은 무시)
    const byRow = new Map<number, CellDiff[]>();
    for (const [key, item] of Object.entries(dirtyCells)) {
      const sep = key.indexOf('_'); // 행 번호는 숫자이므로 첫 '_' 이후가 컬럼명 (컬럼명에 '_' 가능)
      const row = Number(key.slice(0, sep));
      if (deletedRows.has(row)) continue;
      const cells = byRow.get(row) ?? [];
      cells.push({ column_name: key.slice(sep + 1), original_value: item.original, new_value: item.current });
      byRow.set(row, cells);
    }
    for (const [row, cells] of byRow) {
      const original = queryResult.rows[row]?.values;
      if (!original) continue;
      const pk = keyOf(original);
      if (!pk) return { diffs: [], error: t('app.notEditable') };
      diffs.push({ ...base, action: 'Update', primary_keys: pk, changed_cells: cells, insert_values: {} });
    }

    // INSERT (NULL 인 컬럼은 생략해서 DB 기본값/자동 증가가 적용되게 함)
    for (const values of newRows) {
      const insert: Record<string, DataValue> = {};
      cols.forEach((c, i) => {
        if (values[i] && values[i].type !== 'Null') insert[c.name] = values[i];
      });
      diffs.push({ ...base, action: 'Insert', primary_keys: {}, changed_cells: [], insert_values: insert });
    }

    return { diffs, error: null };
  };

  const callGridApply = async (diffs: RowDiff[], dryRun: boolean) => {
    // 수동 커밋 모드: 탭의 세션 트랜잭션 안에서 실행하고 커밋하지 않는다
    const tab = tabs.find((x) => x.id === activeTabId);
    const txSession = !dryRun && tab && txModeOf(tab, currentConnection) === 'manual' ? tab.id : undefined;
    const res = await fetch('/api/grid/apply', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        kind: dbKindFromUrl(currentConnection!.connection_url),
        connection_url: currentConnection!.connection_url,
        diffs,
        dry_run: dryRun,
        tx_session: txSession,
      }),
    });
    const data = (await res.json()) as {
      statements: { sql: string; affected: number }[];
      committed: boolean;
      error: string | null;
      tx_pending?: boolean;
    };
    if (txSession && typeof data.tx_pending === 'boolean') setTabTx(txSession, { txPending: data.tx_pending });
    return data;
  };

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

  // Apply SQL 역생성 (미리보기)
  const triggerApplySqlGeneration = async () => {
    if (!queryResult || !currentConnection) return;
    if (pendingCount === 0) {
      setApplySql(null);
      setApplyError(null);
      return;
    }

    const { diffs, error } = buildDiffs();
    if (error) {
      setApplySql(null);
      setApplyError(error);
      return;
    }

    try {
      const data = await callGridApply(diffs, true);
      setApplySql(data.error ? null : data.statements.map((s) => s.sql).join('\n'));
      setApplyError(data.error);
    } catch (err) {
      setApplyError(String(err));
    }
  };

  // 변경 사항이 바뀔 때마다 미리보기 SQL 갱신
  useEffect(() => {
    triggerApplySqlGeneration();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dirtyCells, newRows, deletedRows, gridContext]);

  // Add row: 빈 행을 맨 아래에 추가
  const handleAddRow = useStableCallback(() => {
    if (!queryResult || !editable) return;
    setNewRows((prev) => [...prev, queryResult.columns.map((): DataValue => ({ type: 'Null' }))]);
  });

  const handleNewRowChange = useCallback(
    (k: number, col: number, value: DataValue) =>
      setNewRows((prev) => prev.map((r, i) => (i === k ? r.map((v, c) => (c === col ? value : v)) : r))),
    [],
  );

  // Delete selected row: 새 행이면 제거, 기존 행이면 삭제 표시 토글
  const handleDeleteRow = useStableCallback((row: number | null) => {
    if (row === null || !queryResult || !editable) return;
    const originalCount = queryResult.rows.length;
    if (row >= originalCount) {
      setNewRows((prev) => prev.filter((_, i) => i !== row - originalCount));
    } else {
      setDeletedRows((prev) => {
        const next = new Set(prev);
        if (next.has(row)) next.delete(row);
        else next.add(row);
        return next;
      });
    }
  });

  // Revert: 모든 대기 변경(셀 수정/추가/삭제) 취소
  const handleRevert = useCallback(() => {
    setDirtyCells({});
    setNewRows([]);
    setDeletedRows(new Set());
    setApplySql(null);
    setApplyError(null);
  }, []);

  // Apply 버튼 클릭 시 모달 열기
  const handleApplyClick = useStableCallback(() => {
    if (pendingCount === 0) return;
    setApplyModalOpen(true);
  });

  const handleFetchMore = useStableCallback(() => fetchMore(false));
  const handleFetchAll = useStableCallback(() => fetchMore(true));
  const handleClearConsole = useCallback(() => setConsoleLog([]), []);

  // Apply 확정: 실제로 DB 에 반영 (트랜잭션, 행마다 정확히 1행 반영되어야 커밋)
  const handleConfirmApply = async () => {
    if (!queryResult || !currentConnection) return;
    const { diffs, error } = buildDiffs();
    if (error) {
      setApplyError(error);
      return;
    }

    try {
      const data = await callGridApply(diffs, false);
      // 수동 커밋 세션: 오류가 없으면 반영됐지만 커밋 대기
      const inSession = typeof data.tx_pending === 'boolean';
      const applied = data.committed || (inSession && !data.error);
      data.statements.forEach((s) =>
        log({
          kind: applied ? 'apply' : 'error',
          sql: s.sql,
          affected: s.affected,
          error: applied ? undefined : '',
          uncommitted: applied && !data.committed ? true : undefined,
        }),
      );
      if (data.error) {
        log({ kind: 'error', sql: '', error: data.error });
        setApplyError(data.error);
        return; // 모달을 열어 둔 채 오류 표시 (롤백됨)
      }

      setApplyModalOpen(false);
      // 자동 증가 ID 등 DB 의 실제 상태를 보여주기 위해 마지막 쿼리를 다시 실행
      if (lastRun.current) {
        await runResolved('statement', lastRun.current.text, lastRun.current.variables);
      } else {
        handleRevert();
      }
    } catch (err) {
      setApplyError(String(err));
    }
  };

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
      preview: firstLine(live ? sql : x.sql),
      multi: x.kind === 'multi',
    };
  });
  // 탭 줄: 접속별 세트 모드에서는 현재 접속의 탭만 표시 (Ctrl+E 목록은 전체)
  const visibleTabItems = perConnection
    ? tabItems.filter((it) => {
        if (it.id === activeTabId) return true;
        return tabs.find((x) => x.id === it.id)?.connectionId === currentConnection?.id;
      })
    : tabItems;
  // Ctrl+E 목록: 현재 탭 → 최근 사용 순
  const switcherItems = [...tabItems].sort((p, q) => {
    if (p.id === activeTabId) return -1;
    if (q.id === activeTabId) return 1;
    return (tabs.find((x) => x.id === q.id)?.lastUsed ?? 0) - (tabs.find((x) => x.id === p.id)?.lastUsed ?? 0);
  });

  const isProduction = currentConnection?.environment.level === 'production';
  const dirtyCount = pendingCount;

  return (
    <div className="flex flex-col h-screen w-screen bg-jb-bg text-jb-text overflow-hidden font-sans select-none">
      {/* 메인 3단 DataGrip 레이아웃: 좌측 사이드바 + 중앙 (에디터 & 결과 그리드) + 우측 인스펙터 패널 */}
      <div className="flex-1 flex overflow-hidden">
        {/* [1] 좌측 커넥션 & 스키마 트리 (Database Explorer) */}
        <div style={{ width: sidebarW }} className="shrink-0 h-full">
          <Sidebar
            connections={connections}
            currentConnection={currentConnection}
            onSelectConnection={(c) => selectConnection(c)}
            onTableDoubleClick={handleTableDoubleClick}
            onRoutineOpen={openRoutineDefinition}
            onAddConnection={() => setDsModal({ isOpen: true, editing: null })}
            onEditConnection={(c) => setDsModal({ isOpen: true, editing: c })}
            reloadToken={cacheVersion}
            onOpenCacheManager={() => setCacheModalOpen(true)}
            groups={connectionGroups}
            connState={connState}
            onDisconnect={disconnectConnection}
          />
        </div>
        <ResizeHandle
          direction="horizontal"
          onDragStart={() => (dragStart.current.sidebarW = sidebarW)}
          onDrag={(d) => setSidebarW(clamp(dragStart.current.sidebarW + d, 160, 600))}
        />

        {/* [2] 중앙 에디터 및 하단 결과 영역 */}
        <main className="flex-1 flex flex-col min-w-0 overflow-hidden">
          {/* 중앙 상단: 쿼리 에디터 영역 */}
          <div className="flex-1 min-h-[160px] overflow-hidden flex flex-col">
            <EditorArea
              doc={editorDoc}
              onSqlChange={handleSqlChange}
              currentConnection={currentConnection}
              tabBar={
                <TabBar
                  tabs={visibleTabItems}
                  activeId={activeTabId}
                  singleTab={settings.editor.singleTab}
                  switchKey={settings.keymap.switchTab}
                  onSelect={switchTab}
                  onClose={closeTab}
                  onCloseMany={closeTabs}
                  onAdd={addTab}
                  onAddMulti={addMultiTab}
                  onRename={renameTab}
                  onOpenSwitcher={() => setSwitcherOpen(true)}
                />
              }
              onAction={handleAction}
              onSelectionChange={(info) => { selectionRef.current = info; }}
              onCheckVariables={handleCheckVariables}
              multiTargets={activeTab?.kind === 'multi' ? multiTargetsOf(activeTab) : null}
              onEditTargets={editMultiTargets}
              multiPending={activeTab?.kind === 'multi' ? activeTab.multiTxPending : undefined}
              isRunning={isRunning}
              schemaName={currentSchema}
              txMode={activeTab ? txModeOf(activeTab, currentConnection) : 'auto'}
              txPending={!!activeTab?.txPending}
              onTxModeChange={changeTxMode}
              onCommit={() => endTx('commit')}
              onRollback={() => endTx('rollback')}
              runError={activeTab?.runError ?? null}
              onDismissError={() => setTabRunError(activeTabId, null)}
            />
          </div>

          {/* 중앙 하단: 추가 정보 및 데이터 그리드 (Services / Result 1) */}
          <ResizeHandle
            direction="vertical"
            onDragStart={() => (dragStart.current.bottomH = bottomH)}
            onDrag={(d) => setBottomH(clamp(dragStart.current.bottomH - d, 100, window.innerHeight - 200))}
          />
          <div style={{ height: bottomH }} className="shrink-0">
            <BottomPanel
              data={queryResult}
              onCellChange={handleCellChange}
              dirtyCells={dirtyCells}
              onSelectCell={handleSelectCell}
              gridStateKey={activeTabId}
              gridActive={gridActiveRef.current}
              onGridActiveChange={handleGridActiveChange}
              onApplyClick={handleApplyClick}
              tableName={gridContext?.table ?? ''}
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
              onDeleteRow={handleDeleteRow}
              onRevert={handleRevert}
              connectionName={currentConnection?.name ?? null}
              multiRun={multiRun}
              multiView={activeTab?.multiView ?? 'merged'}
              onMultiViewChange={handleMultiViewChange}
              resultSeq={resultSeq}
            />
          </div>
        </main>

        {/* [3] 우측: 스크립트 및 JSON-VIEW 인스펙터 패널 */}
        {isRightPanelOpen && (
          <ResizeHandle
            direction="horizontal"
            onDragStart={() => (dragStart.current.rightW = rightW)}
            onDrag={(d) => setRightW(clamp(dragStart.current.rightW - d, 220, 800))}
          />
        )}
        <div style={isRightPanelOpen ? { width: rightW } : undefined} className="shrink-0 h-full">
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
        eol={sql.includes('\r\n') ? 'CRLF' : 'LF'}
        hasMore={fetchInfo.hasMore}
        pool={poolStatus}
        connState={connState}
      />

      {/* 팝업 모달들 */}
      <VariableModal
        isOpen={variableModal.isOpen}
        onClose={() => setVariableModal({ ...variableModal, isOpen: false })}
        variables={variableModal.variables}
        onConfirm={(values) => {
          const p = pendingRun.current ?? { mode: 'statement' as RunMode, text: resolveRunText('statement') };
          pendingRun.current = null;
          runResolved(p.mode, p.text, values);
        }}
      />

      <ApplyModal
        isOpen={applyModalOpen}
        onClose={() => setApplyModalOpen(false)}
        sql={applySql}
        error={applyError}
        isProduction={isProduction}
        onConfirm={handleConfirmApply}
      />

      <TabSwitcher
        isOpen={switcherOpen}
        tabs={switcherItems}
        activeId={activeTabId}
        switchKey={settings.keymap.switchTab}
        onSelect={switchTab}
        onClose={closeTab}
        onDismiss={() => setSwitcherOpen(false)}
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
        onConnect={(c) => selectConnection(c)}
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
