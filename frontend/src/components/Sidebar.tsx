import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronRight,
  ChevronDown,
  Table2,
  Key,
  Folder,
  RefreshCw,
  Plus,
  Server,
  Pencil,
  Unplug,
  Eye,
  Archive,
  Loader2,
  AlertCircle,
  SquareFunction,
  Workflow,
  Link2,
  CornerDownLeft,
  Search,
  X,
  Copy,
  Play,
  FileCode,
  ChevronsDownUp,
  ChevronsUpDown,
  ListOrdered,
  TableProperties,
  ArrowLeftRight,
} from 'lucide-react';
import { ContextMenu, ContextMenuState, MenuItem } from './ContextMenu';
import { TruncatedError } from './TruncatedError';
import { useHoverPopup } from './HoverPopup';
import { readableTextOn } from '../utils/readableText';
import { ConnState, ConnectionProfile } from '../types';
import { useI18n } from '../i18n';
import { dbKindFromUrl } from '../utils/dbKind';
import { buildSections, flattenSections } from '../utils/groups';
import { postJson } from '../utils/api';
import { useSettings } from '../settings';
import { useMessage } from './MessageDialog';
import { CursorObject, cursorObjectKey } from '../utils/cursorObject';
import { localizeServerNote } from '../utils/serverNotes';

interface SidebarProps {
  connections: ConnectionProfile[];
  currentConnection: ConnectionProfile | null;
  onSelectConnection: (conn: ConnectionProfile) => void;
  /** 테이블 더블클릭(Quick Query). conn: 그 테이블이 있는 접속 (현재 접속이 아닌 트리에서 열면 그 접속의 탭으로) */
  onTableDoubleClick: (tableName: string, conn?: ConnectionProfile) => void;
  /** 프로시저/함수 더블클릭: 정의를 새 탭에 연다 (conn: 그 루틴이 있는 접속) */
  onRoutineOpen: (r: { schema: string; name: string; is_function: boolean }, conn?: ConnectionProfile) => void;
  /** 테이블/뷰 컨텍스트 메뉴 '테이블 정의 열기': 컬럼·제약조건·인덱스 등을 보여 주는 탭을 연다 */
  onTableOpen: (ref: { schema: string; name: string }, conn?: ConnectionProfile) => void;
  onAddConnection: () => void;
  onEditConnection: (conn: ConnectionProfile) => void;
  /** 스키마 캐시가 바뀌면 증가 (트리 다시 읽기) */
  reloadToken: number;
  onOpenCacheManager: () => void;
  /** 접속 그룹 순서 */
  groups: string[];
  /** 현재 접속의 연결 상태 (인디케이터) */
  connState?: ConnState;
  /** 현재 접속의 커넥션 끊기 */
  onDisconnect?: (conn: ConnectionProfile) => void | Promise<void>;
  /** DB 연결이 열려 있는 접속 ID. 현재 접속과 함께 루트 노드 목록으로 보여 준다 */
  connectedIds?: string[];
  /** 루트 노드(접속) 클릭: 그 접속의 탭으로 에디터를 바꾼다 */
  onOpenConnection?: (conn: ConnectionProfile) => void;
  /** 활성 에디터 커서가 가리키는 오브젝트 (현재 접속의 에디터일 때만). 에디터와 동기화가 켜져 있으면 트리에서 찾아 선택한다 */
  cursorObject?: CursorObject | null;
  /** 현재 접속의 기본 스키마 (스키마 없이 쓴 이름을 찾을 때 먼저 본다) */
  defaultSchema?: string | null;
}

/* ------------------------------------------------------------------ 스키마 트리 데이터 */

interface TreeTable {
  name: string;
  schema: string;
  is_view: boolean;
}
/** 프로시저/함수 파라미터 (함수 반환값은 mode = RETURN, name = '') */
interface TreeParam {
  name: string;
  data_type: string;
  mode: string;
  has_default: boolean;
}
/** 프로시저/함수 (사이드바에서 하나의 그룹) */
interface TreeRoutine {
  name: string;
  schema: string;
  is_function: boolean;
  valid: boolean;
  params?: TreeParam[];
}
/** 시노님 (owner 가 PUBLIC 이면 공용) */
interface TreeSynonym {
  owner: string;
  name: string;
  target_owner: string;
  target_name: string;
}
/** 시퀀스 (Oracle / PostgreSQL / SQL Server). 숫자는 문자열 */
interface TreeSequence {
  schema: string;
  name: string;
  increment_by: string;
  min_value?: string | null;
  max_value?: string | null;
  last_value?: string | null;
  cycle: boolean;
  cache_size?: string | null;
}
interface TreeSchema {
  name: string;
  /** 캐시 키 (갱신 요청에 사용). 이전 서버 응답에서는 없음 → name */
  key?: string;
  tables: TreeTable[];
  /** 지원하지 않는 DB 나 이전 서버 응답에서는 없음 */
  routines?: TreeRoutine[];
  synonyms?: TreeSynonym[];
  /** 시퀀스가 없는 DB 나 이전 서버 응답에서는 없음 */
  sequences?: TreeSequence[];
  error?: string | null;
  loaded_at_ms?: number;
}
interface TreeColumn {
  name: string;
  type_name: string;
  is_pk: boolean;
  nullable: boolean;
}
/** 캐시를 개별 갱신할 수 있는 트리 노드 (뷰는 table) */
type ObjType = 'schema' | 'table' | 'routine' | 'synonym';
interface ObjRef {
  type: ObjType;
  schema_key: string;
  /** schema 는 스키마 표시 이름 */
  name: string;
  /** table 이면 컬럼 캐시를 지우는 데 쓰는 실제 스키마명 */
  schema?: string;
}
interface RefreshResult {
  type: ObjType;
  schema_key: string;
  name: string;
  ok: boolean;
  removed: boolean;
  error: string | null;
}
type TreeState = { status: 'loading' } | { status: 'ok'; schemas: TreeSchema[] } | { status: 'error'; error: string };
type ColumnState = { status: 'loading' } | { status: 'ok'; columns: TreeColumn[] } | { status: 'error'; error: string };

/** 오브젝트 검색: 입력이 멈춘 뒤 거르기까지의 시간 */
const SEARCH_DELAY_MS = 300;

/** 접속이 바뀌거나 URL 이 수정되면 다른 캐시 키가 되어 자동으로 새로 조회된다. */
const cacheKeyOf = (c: ConnectionProfile) => `${c.id}|${c.connection_url}|${c.shared_cache ?? ''}`;

const envLabel = (c: ConnectionProfile) =>
  typeof c.environment.level === 'string' ? c.environment.level.toUpperCase() : 'CUSTOM';

/* ------------------------------------------------------------------ Active Data Source: 입력으로 검색하는 콤보박스 */

interface ComboProps {
  connections: ConnectionProfile[];
  groups: string[];
  current: ConnectionProfile | null;
  onSelect: (c: ConnectionProfile) => void;
}

const ConnectionCombobox: React.FC<ComboProps> = ({ connections: unordered, groups, current, onSelect }) => {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  // 그룹 순서대로 정렬 (미분류 → 그룹 순서)
  const connections = useMemo(() => flattenSections(buildSections(unordered, groups)), [unordered, groups]);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  /** 펼친 목록의 위치: 입력칸보다 넓게, 사이드바 폭(좌우 8px 여백)까지 */
  const [panel, setPanel] = useState<{ left: number; width: number } | null>(null);

  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const wrap = wrapRef.current;
      const aside = wrap?.closest('aside');
      if (!wrap || !aside) return setPanel(null);
      const w = wrap.getBoundingClientRect();
      const a = aside.getBoundingClientRect();
      setPanel({ left: a.left + 8 - w.left, width: Math.max(w.width, a.width - 16) });
    };
    place();
    window.addEventListener('resize', place);
    // 사이드바 폭을 드래그로 바꾸는 경우
    const ro = new ResizeObserver(place);
    const aside = wrapRef.current?.closest('aside');
    if (aside) ro.observe(aside);
    return () => {
      window.removeEventListener('resize', place);
      ro.disconnect();
    };
  }, [open]);

  // 이름, URL, 환경(production 등)에서 부분 일치 (대소문자 무시)
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return connections;
    return connections.filter((c) => `${c.name} ${c.connection_url} ${envLabel(c)}`.toLowerCase().includes(q));
  }, [connections, query]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [cursor, open]);

  const openList = () => {
    setQuery('');
    setCursor(Math.max(0, connections.findIndex((c) => c.id === current?.id)));
    setOpen(true);
  };

  const pick = (c: ConnectionProfile | undefined) => {
    if (c) onSelect(c);
    setOpen(false);
    inputRef.current?.blur();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (!open && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      e.preventDefault();
      openList();
      return;
    }
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        setCursor((c) => Math.min(filtered.length - 1, c + 1));
        break;
      case 'ArrowUp':
        e.preventDefault();
        setCursor((c) => Math.max(0, c - 1));
        break;
      case 'Enter':
        e.preventDefault();
        pick(filtered[cursor]);
        break;
      case 'Escape':
        e.preventDefault();
        setOpen(false);
        inputRef.current?.blur();
        break;
      default:
    }
  };

  return (
    <div ref={wrapRef} className="relative flex-1 min-w-0">
      <input
        ref={inputRef}
        value={open ? query : current?.name ?? ''}
        placeholder={open ? t('sidebar.searchPlaceholder') : undefined}
        onFocus={openList}
        onBlur={() => setOpen(false)}
        onChange={(e) => {
          setQuery(e.target.value);
          setCursor(0);
          setOpen(true);
        }}
        onKeyDown={onKeyDown}
        aria-label={t('sidebar.activeDataSource')}
        data-testid="active-connection"
        className={`w-full text-jb-text text-xs rounded pl-1.5 pr-5 py-1 focus:outline-none font-semibold truncate border ${
          open ? 'bg-jb-bg border-jb-accent font-mono' : 'bg-transparent border-transparent hover:bg-jb-hover cursor-pointer'
        }`}
      />
      {!open && <ChevronDown className="absolute right-1 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-jb-muted pointer-events-none" />}
      {open && (
        <div
          ref={listRef}
          style={panel ? { left: panel.left, width: panel.width } : undefined}
          className={`absolute z-30 mt-1 max-h-60 overflow-y-auto bg-jb-panel border border-jb-border rounded shadow-2xl ${panel ? '' : 'left-0 right-0'}`}
        >
          {filtered.length === 0 ? (
            <div className="px-2 py-2 text-jb-muted text-[11px]">{t('sidebar.noMatch')}</div>
          ) : (
            filtered.map((c, idx) => (
              <React.Fragment key={c.id}>
                {/* 그룹이 바뀌는 지점에 그룹 제목 (미분류는 제목 없음) */}
                {c.group && (idx === 0 || filtered[idx - 1].group !== c.group) && (
                  <div className="px-2 pt-1.5 pb-0.5 text-[10px] font-semibold uppercase tracking-wider text-jb-muted border-t border-jb-border/60 first:border-t-0">
                    {c.group}
                  </div>
                )}
              <div
                data-idx={idx}
                // blur 로 목록이 닫히기 전에 선택되도록 mousedown 에서 처리
                onMouseDown={(e) => {
                  e.preventDefault();
                  pick(c);
                }}
                onMouseEnter={() => setCursor(idx)}
                title={`${c.name}
${c.connection_url}`}
                className={`flex items-center justify-between px-2 py-1.5 cursor-pointer ${idx === cursor ? 'bg-jb-accent/25' : ''}`}
              >
                <div className="min-w-0">
                  <div className={`truncate font-mono ${c.id === current?.id ? 'text-jb-accent font-semibold' : ''}`}>
                    {c.name}
                    {c.secret_missing && (
                      <span className="ml-1 text-jb-warn" title={t('ds.secretMissing')}>
                        ⚠
                      </span>
                    )}
                  </div>
                  <div className="truncate text-[10px] text-jb-muted">{c.connection_url}</div>
                </div>
                {/* 환경 이름 글자 대신 색 점 (이름은 마우스를 올리면) */}
                <span
                  title={envLabel(c)}
                  className="ml-2 shrink-0 w-2 h-2 rounded-full"
                  style={{ backgroundColor: c.environment.primary_color }}
                />
              </div>
              </React.Fragment>
            ))
          )}
        </div>
      )}
    </div>
  );
};

/* ------------------------------------------------------------------ 사이드바 */

export const Sidebar: React.FC<SidebarProps> = ({
  connections,
  currentConnection,
  onSelectConnection,
  onTableDoubleClick,
  onRoutineOpen,
  onTableOpen,
  onAddConnection,
  onEditConnection,
  reloadToken,
  onOpenCacheManager,
  groups,
  connState = 'none',
  onDisconnect,
  connectedIds = [],
  onOpenConnection,
  cursorObject = null,
  defaultSchema = null,
}) => {
  const { t } = useI18n();
  const { settings, setEditor } = useSettings();
  const syncEditor = settings.editor.treeSyncEditor ?? false;
  const connectedOnly = settings.editor.treeConnectedOnly ?? true;
  const byGroup = settings.editor.treeByGroup ?? false;
  const [trees, setTrees] = useState<Record<string, TreeState>>({});
  const [columns, setColumns] = useState<Record<string, ColumnState>>({});
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  /** 오브젝트 트리 검색어 (이름 부분 일치, 대소문자 무시) */
  const [filter, setFilter] = useState('');
  // 입력이 300ms 멈춘 뒤에 트리를 거른다 (큰 스키마에서 글자마다 트리를 다시 그리지 않도록). 지우기(Esc, X)는 바로 적용
  const [appliedFilter, setAppliedFilter] = useState('');
  useEffect(() => {
    if (filter === '') {
      setAppliedFilter('');
      return;
    }
    const timer = setTimeout(() => setAppliedFilter(filter), SEARCH_DELAY_MS);
    return () => clearTimeout(timer);
  }, [filter]);
  const q = appliedFilter.trim().toLowerCase();
  const hit = (name: string) => !q || name.toLowerCase().includes(q);
  const [refreshing, setRefreshing] = useState(false);
  const lastToken = useRef(reloadToken);
  /** 트리 노드 우클릭 메뉴 */
  const [treeMenu, setTreeMenu] = useState<ContextMenuState | null>(null);
  /** 선택된 노드 (노드 id → 갱신 대상). 클릭: 하나만, Ctrl/⌘+클릭: 추가/제거, Shift+클릭: 범위 */
  const [selected, setSelected] = useState<Record<string, ObjRef>>({});
  const anchorRef = useRef<string | null>(null);
  /** 캐시 갱신 중인 노드 id */
  const [busyNodes, setBusyNodes] = useState<Record<string, boolean>>({});
  /** 개별 갱신이 실패한 노드 id → 오류 */
  const [nodeErrors, setNodeErrors] = useState<Record<string, string>>({});

  const conn = currentConnection;
  const key = conn ? cacheKeyOf(conn) : null;
  const tree = key ? trees[key] : undefined;
  // 트리를 읽는 접속: 현재 접속과 DB 연결이 열려 있는 접속. 나머지는 접속해야 트리를 읽는다 (트리를 읽으면 DB 에 연결되므로)
  const isLive = (c: ConnectionProfile) => c.id === conn?.id || connectedIds.includes(c.id);
  const liveConns = connections.filter(isLive);
  // 트리(스키마 캐시)를 읽는 접속: 비밀번호·암호화 키를 아직 입력받지 않은 접속은 뺀다.
  // 입력 전에 읽으면 암호화 SQLite 같은 DB 가 열리지 않아 오류로 표시된다. 입력해 접속하면 login_required 가 풀려 그때 읽는다
  const treeConns = liveConns.filter((c) => !c.login_required);
  // 루트 노드 (접속 목록 순서): 활성 DB만이면 트리를 읽는 접속, 아니면 모든 접속
  const openConns = connectedOnly ? liveConns : connections;
  // 그룹 보기: 루트 노드를 접속 그룹 폴더로 묶는다 (Connection Manager 와 같은 순서, 접속이 없는 그룹은 뺀다)
  const groupSections = byGroup ? buildSections(openConns, groups).filter((s) => s.items.length > 0) : null;
  const roots = groupSections ? flattenSections(groupSections) : openConns;
  const groupNodeId = (name: string | null) => `group|${name ?? ''}`;

  /* ---- 접속(루트 노드) 여러 개 선택: Ctrl/⌘+클릭 추가/제거, Shift+클릭 범위, 트리에 포커스가 있을 때 Ctrl+A 전체 */
  const message = useMessage();
  const [selConns, setSelConns] = useState<string[]>([]);
  // Active Data Source 줄에 마우스를 올리면 환경 배지·접속 이름·URL 팝업
  const connTip = useHoverPopup<HTMLDivElement>(420);
  const connAnchor = useRef<string | null>(null);
  // 목록에서 사라진 접속(끊김)은 선택에서 뺀다
  const rootIds = roots.map((c) => c.id).join('|');
  useEffect(() => {
    const alive = rootIds.split('|');
    setSelConns((prev) => {
      const next = prev.filter((id) => alive.includes(id));
      return next.length === prev.length ? prev : next;
    });
  }, [rootIds]);
  const multiSelected = selConns.length > 1;
  /** 접속 노드 클릭의 선택 처리. 선택만 바꿨으면(Ctrl/Shift) true: 접속 전환·펼치기는 하지 않는다 */
  const selectRoot = (e: React.MouseEvent, id: string): boolean => {
    if (e.shiftKey && connAnchor.current) {
      const ids = roots.map((c) => c.id);
      const a = ids.indexOf(connAnchor.current);
      const b = ids.indexOf(id);
      if (a >= 0 && b >= 0) {
        const [from, to] = a < b ? [a, b] : [b, a];
        setSelConns(ids.slice(from, to + 1));
        return true;
      }
    }
    if (e.ctrlKey || e.metaKey) {
      connAnchor.current = id;
      setSelConns((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
      return true;
    }
    connAnchor.current = id;
    setSelConns([id]);
    return false;
  };
  /** 선택한 접속들의 커넥션을 끊는다 (한 번 묻고 접속마다 차례로. 커밋하지 않은 세션이 있는 접속은 그 접속에서 다시 묻는다) */
  const disconnectSelected = async () => {
    if (!onDisconnect) return;
    const targets = roots.filter((c) => selConns.includes(c.id) && isLive(c));
    if (targets.length === 0) return;
    const ok = await message.confirm({
      title: t('conn.disconnectManyTitle'),
      // 접속 이름·환경 배지 없이 수량만 (여러 개를 고르면 목록이 길어진다). 확인이 필요한 환경이 섞여 있으면 위험 표시
      message: t('conn.confirmDisconnectMany', { n: targets.length }),
      danger: targets.some((c) => c.environment.require_confirmation_for_dml),
      confirmLabel: t('conn.disconnect'),
    });
    if (!ok) return;
    for (const c of targets) await onDisconnect(c);
    setSelConns([]);
  };
  const rootStateOf = (c: ConnectionProfile): ConnState => (c.id === conn?.id ? connState : connectedIds.includes(c.id) ? 'connected' : 'none');
  const rootsKey = treeConns.map(cacheKeyOf).join('\n');

  const post = async <T,>(path: string, body: unknown): Promise<T> => {
    const res = await postJson(path, body);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  };

  // quiet=true 면 기존 트리를 보여 둔 채 백그라운드로 다시 읽는다
  const loadTree = async (c: ConnectionProfile, quiet = false) => {
    const k = cacheKeyOf(c);
    if (!quiet) setTrees((prev) => ({ ...prev, [k]: { status: 'loading' } }));
    try {
      const data = await post<{ schemas: TreeSchema[]; error: string | null }>('/api/schema/tree', {
        kind: dbKindFromUrl(c.connection_url),
        connection_url: c.connection_url,
        connection_id: c.id,
      });
      setTrees((prev) => ({
        ...prev,
        [k]: data.error ? { status: 'error', error: data.error } : { status: 'ok', schemas: data.schemas },
      }));
    } catch (err) {
      setTrees((prev) => ({ ...prev, [k]: { status: 'error', error: String(err) } }));
    }
  };

  // 루트 노드의 접속이 생기거나(또는 접속 정보가 수정되면) 그 접속의 트리를 불러온다. 이미 불러온 접속은 캐시를 재사용.
  // 스키마 캐시가 바뀌면(reloadToken) 서버 캐시에서 다시 읽는다.
  useEffect(() => {
    const reload = reloadToken !== lastToken.current;
    for (const c of treeConns) {
      if (!trees[cacheKeyOf(c)]) loadTree(c);
      else if (reload) loadTree(c, true);
    }
    lastToken.current = reloadToken;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rootsKey, reloadToken]);

  // 새로고침: 대상 스키마를 DB 에서 다시 읽어 캐시를 갱신한 뒤 트리를 갱신
  const refreshConn = async (conn: ConnectionProfile) => {
    // 비밀번호·키 입력 전에는 DB 를 열 수 없다 (입력하면 트리를 읽는다)
    if (conn.login_required) return;
    const key = cacheKeyOf(conn);
    setRefreshing(true);
    try {
      await post('/api/cache/refresh', { kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url, connection_id: conn.id });
      setColumns((prev) => Object.fromEntries(Object.entries(prev).filter(([k]) => !k.startsWith(`${key}|`))));
      await loadTree(conn, true);
    } catch (err) {
      setTrees((prev) => ({ ...prev, [key]: { status: 'error', error: String(err) } }));
    } finally {
      setRefreshing(false);
    }
  };
  const refresh = () => {
    if (conn) void refreshConn(conn);
  };

  // 접속을 고르면 그 접속의 트리를 펼친다
  useEffect(() => {
    if (!conn) return;
    const current = `${cacheKeyOf(conn)}|root`;
    setExpanded((prev) => {
      const next = { ...prev };
      next[current] = true;
      // 고른 접속이 접힌 그룹 폴더 안에 숨지 않게 그 폴더는 편다
      next[groupNodeId(conn.group || null)] = true;
      return next;
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [conn?.id]);

  /* ---- 에디터와 동기화: 커서가 가리키는 테이블·컬럼·프로시저/함수의 노드를 펼쳐 선택하고 보이게 스크롤 */
  const treeBoxRef = useRef<HTMLDivElement>(null);
  const columnsRef = useRef(columns);
  columnsRef.current = columns;
  /** 선택한 뒤 보이게 스크롤할 노드 id (렌더가 끝난 뒤 스크롤) */
  const [scrollTarget, setScrollTarget] = useState<string | null>(null);
  useEffect(() => {
    if (!scrollTarget) return;
    const el = treeBoxRef.current?.querySelector(`[data-node-id="${CSS.escape(scrollTarget)}"]`);
    el?.scrollIntoView({ block: 'nearest' });
  }, [scrollTarget, expanded, columns]);
  const syncKey = cursorObjectKey(cursorObject);
  useEffect(() => {
    if (!syncEditor || !conn || !cursorObject || tree?.status !== 'ok') return;
    let cancelled = false;
    void locateObject(conn, tree.schemas, cursorObject).then((hit) => {
      if (cancelled || !hit) return;
      setExpanded((prev) => ({ ...prev, [groupNodeId(conn.group || null)]: true, ...Object.fromEntries(hit.open.map((id) => [id, true])) }));
      anchorRef.current = hit.id;
      setSelected({ [hit.id]: hit.ref });
      setScrollTarget(hit.id);
    });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [syncEditor, conn?.id, syncKey, tree]);

  /** 테이블 컬럼 (이미 읽었으면 그대로, 아니면 서버 캐시에서 읽어 트리 상태에도 넣는다) */
  const fetchColumns = async (c: ConnectionProfile, tbl: { schema: string; name: string }): Promise<TreeColumn[] | null> => {
    const colKey = `${cacheKeyOf(c)}|col|${tbl.schema}|${tbl.name}`;
    const have = columnsRef.current[colKey];
    if (have?.status === 'ok') return have.columns;
    try {
      const data = await post<{ columns: TreeColumn[]; error: string | null }>('/api/schema/columns', {
        kind: dbKindFromUrl(c.connection_url),
        connection_url: c.connection_url,
        connection_id: c.id,
        schema: tbl.schema,
        table: tbl.name,
      });
      if (data.error) return null;
      setColumns((prev) => ({ ...prev, [colKey]: { status: 'ok', columns: data.columns } }));
      return data.columns;
    } catch {
      return null;
    }
  };

  /** 커서 오브젝트를 트리에서 찾는다: 선택할 노드와 펼쳐야 할 조상 노드들. 스키마가 없으면 기본 스키마부터 */
  const locateObject = async (
    c: ConnectionProfile,
    schemas: TreeSchema[],
    obj: CursorObject,
  ): Promise<{ id: string; ref: ObjRef; open: string[] } | null> => {
    const key = cacheKeyOf(c);
    const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
    // 대소문자까지 같은 이름을 먼저, 없으면 대소문자 무시
    const find = <T extends { name: string }>(list: T[] | undefined, name: string) =>
      list?.find((x) => x.name === name) ?? list?.find((x) => same(x.name, name));
    const schemasFor = (schema: string | null) =>
      schema
        ? schemas.filter((sch) => same(sch.name, schema) || same(sch.key ?? sch.name, schema))
        : [...schemas].sort((a, b) => Number(!defaultSchema || !same(b.name, defaultSchema)) - Number(!defaultSchema || !same(a.name, defaultSchema)));
    const tableHit = (ref: { schema: string | null; name: string }) => {
      for (const sch of schemasFor(ref.schema)) {
        const sid = `${key}|sch|${sch.name}`;
        const tbl = find(sch.tables, ref.name);
        if (tbl) {
          return {
            tbl,
            id: `${key}|tbl|${tbl.schema}|${tbl.name}`,
            ref: { type: 'table' as const, schema_key: sch.key ?? sch.name, name: tbl.name, schema: tbl.schema },
            open: [`${key}|root`, sid, `${sid}|${tbl.is_view ? 'views' : 'tables'}`],
          };
        }
      }
      return null;
    };
    if (obj.type === 'table') {
      const hit = tableHit(obj);
      if (hit) return hit;
      // 시노님 이름
      for (const sch of schemasFor(obj.schema)) {
        const sid = `${key}|sch|${sch.name}`;
        const syn = find(sch.synonyms, obj.name);
        if (syn) {
          return {
            id: `${sid}|synonyms|${syn.owner}|${syn.name}`,
            ref: { type: 'synonym', schema_key: sch.key ?? sch.name, name: syn.name },
            open: [`${key}|root`, sid, `${sid}|synonyms`],
          };
        }
      }
      return null;
    }
    if (obj.type === 'routine') {
      for (const sch of schemasFor(obj.schema)) {
        const sid = `${key}|sch|${sch.name}`;
        const r = find(sch.routines, obj.name);
        if (r) {
          return {
            id: `${sid}|routines|${r.schema}|${r.name}`,
            ref: { type: 'routine', schema_key: sch.key ?? sch.name, name: r.name },
            open: [`${key}|root`, sid, `${sid}|routines`],
          };
        }
      }
      return null;
    }
    // 컬럼: 후보 테이블 차례로 컬럼 목록에서 찾는다
    for (const cand of obj.tables) {
      const hit = tableHit(cand);
      if (!hit) continue;
      const cols = await fetchColumns(c, hit.tbl);
      const col = cols ? find(cols, obj.column) : undefined;
      if (col) return { id: `${hit.id}|${col.name}`, ref: hit.ref, open: [...hit.open, hit.id] };
    }
    return null;
  };

  /** 트리 하나 모두 펼치기: 루트, 스키마, 폴더(테이블·뷰·루틴·시노님). 테이블의 컬럼은 열지 않는다 */
  const expandTree = (c: ConnectionProfile) => {
    const key = cacheKeyOf(c);
    const tr = trees[key];
    const ids = [`${key}|root`];
    if (tr?.status === 'ok') {
      for (const sch of tr.schemas) {
        const sid = `${key}|sch|${sch.name}`;
        ids.push(sid, `${sid}|tables`, `${sid}|views`, `${sid}|routines`, `${sid}|synonyms`, `${sid}|sequences`);
      }
    }
    setExpanded((prev) => ({ ...prev, ...Object.fromEntries(ids.map((id) => [id, true])) }));
  };
  /** 트리 하나 모두 접기 (루트 포함) */
  const collapseTree = (c: ConnectionProfile) => {
    const prefix = `${cacheKeyOf(c)}|`;
    setExpanded((prev) => {
      const next: Record<string, boolean> = {};
      for (const [id, open] of Object.entries(prev)) next[id] = id.startsWith(prefix) ? false : open;
      next[`${prefix}root`] = false;
      return next;
    });
  };

  // 커넥션 끊기(현재 접속, 머리글 버튼): 열린 연결이 있을 때만
  const canDisconnect = (!!conn && !!onDisconnect && connState === 'connected') || (!!onDisconnect && multiSelected);
  const disconnect = () => {
    // 접속을 여러 개 골랐으면 고른 접속들을 끊는다
    if (multiSelected) void disconnectSelected();
    else if (conn && onDisconnect) void onDisconnect(conn);
  };

  // 검색 결과: 스키마별 일치 개수 (0 이면 그 스키마는 숨김)
  const matchCount = (sch: TreeSchema) =>
    sch.tables.filter((x) => hit(x.name)).length +
    (sch.routines ?? []).filter((r) => hit(r.name)).length +
    (sch.synonyms ?? []).filter((s) => hit(s.name) || hit(`${s.target_owner}.${s.target_name}`)).length +
    (sch.sequences ?? []).filter((s) => hit(s.name)).length;
  const totalMatches = q
    ? roots.reduce((n, c) => {
        const tr = trees[cacheKeyOf(c)];
        return n + (tr?.status === 'ok' ? tr.schemas.reduce((m, sch) => m + matchCount(sch), 0) : 0);
      }, 0)
    : 0;
  const anyLoaded = roots.some((c) => trees[cacheKeyOf(c)]?.status === 'ok');

  /** 루트 노드 하나(접속)의 오브젝트 트리. 노드 id 에 접속 키가 들어 있어 펼침·선택·컬럼 상태가 접속마다 따로다 */
  const renderTree = (conn: ConnectionProfile, rootState: ConnState) => {
  const key = cacheKeyOf(conn);
  const tree = trees[key];
  const isCurrent = conn.id === currentConnection?.id;
  const refresh = () => void refreshConn(conn);

  // 현재 접속의 루트 노드만 기본 펼침, 다른 접속의 루트와 스키마/폴더/오브젝트는 기본 접힘
  const rootId = `${key}|root`;
  const live = isLive(conn);
  const defaultOpen = (nodeId: string) => isCurrent && nodeId === rootId;
  const toggle = (nodeId: string) => setExpanded((prev) => ({ ...prev, [nodeId]: !(prev[nodeId] ?? defaultOpen(nodeId)) }));

  // 테이블을 펼칠 때 컬럼을 지연 조회
  const toggleTable = (tbl: TreeTable) => {
    const nodeId = `${key}|tbl|${tbl.schema}|${tbl.name}`;
    const colKey = `${key}|col|${tbl.schema}|${tbl.name}`;
    toggle(nodeId);
    if (columns[colKey]) return;
    loadColumns(tbl);
  };

  const loadColumns = (tbl: { schema: string; name: string }) => {
    const colKey = `${key}|col|${tbl.schema}|${tbl.name}`;
    setColumns((prev) => ({ ...prev, [colKey]: { status: 'loading' } }));
    post<{ columns: TreeColumn[]; error: string | null }>('/api/schema/columns', {
      kind: dbKindFromUrl(conn.connection_url),
      connection_url: conn.connection_url,
      connection_id: conn.id,
      schema: tbl.schema,
      table: tbl.name,
    })
      .then((data) =>
        setColumns((prev) => ({
          ...prev,
          [colKey]: data.error ? { status: 'error', error: data.error } : { status: 'ok', columns: data.columns },
        })),
      )
      .catch((err) => setColumns((prev) => ({ ...prev, [colKey]: { status: 'error', error: String(err) } })));
  };

  /* ---- 노드 선택과 개별 캐시 갱신 */

  /** 화면에 보이는 순서의 선택 가능한 노드 (Shift+클릭 범위 선택용). 렌더할 때 채운다 */
  const visibleNodes: { id: string; ref: ObjRef }[] = [];

  const selectNode = (e: React.MouseEvent, id: string, ref: ObjRef) => {
    if (e.shiftKey && anchorRef.current) {
      const a = visibleNodes.findIndex((n) => n.id === anchorRef.current);
      const b = visibleNodes.findIndex((n) => n.id === id);
      if (a >= 0 && b >= 0) {
        const [from, to] = a < b ? [a, b] : [b, a];
        setSelected(Object.fromEntries(visibleNodes.slice(from, to + 1).map((n) => [n.id, n.ref])));
        return;
      }
    }
    anchorRef.current = id;
    if (e.ctrlKey || e.metaKey) {
      setSelected((prev) => {
        const next = { ...prev };
        if (next[id]) delete next[id];
        else next[id] = ref;
        return next;
      });
    } else {
      setSelected({ [id]: ref });
    }
  };

  /** 클릭: 선택. Ctrl/⌘/Shift 가 없을 때만 펼치기/접기도 한다 */
  const onNodeClick = (e: React.MouseEvent, id: string, ref: ObjRef, expand: () => void) => {
    selectNode(e, id, ref);
    if (!e.shiftKey && !e.ctrlKey && !e.metaKey) expand();
  };

  const refreshObjects = async (targets: { id: string; ref: ObjRef }[]) => {
    if (targets.length === 0) return;
    const ids = targets.map((t) => t.id);
    setBusyNodes((prev) => ({ ...prev, ...Object.fromEntries(ids.map((id) => [id, true])) }));
    setNodeErrors((prev) => Object.fromEntries(Object.entries(prev).filter(([id]) => !ids.includes(id))));
    try {
      const data = await post<{ results: RefreshResult[] }>('/api/cache/refresh-objects', {
        kind: dbKindFromUrl(conn.connection_url),
        connection_url: conn.connection_url,
        connection_id: conn.id,
        objects: targets.map(({ ref }) => ({ type: ref.type, schema_key: ref.schema_key, name: ref.name })),
      });
      // 실패한 노드에 오류 표시 (스키마 갱신 결과는 스키마 노드, 나머지는 같은 종류/이름의 노드)
      const errors: Record<string, string> = {};
      for (const t of targets) {
        const r = data.results.find(
          (x) => x.type === t.ref.type && x.schema_key.toLowerCase() === t.ref.schema_key.toLowerCase() && (t.ref.type === 'schema' || x.name === t.ref.name),
        );
        if (r && !r.ok && r.error) errors[t.id] = r.error;
      }
      setNodeErrors((prev) => ({ ...prev, ...errors }));
      // 갱신한 테이블의 컬럼은 다시 읽는다 (펼쳐져 있으면 바로, 아니면 다음에 펼칠 때)
      const refreshedSchemas = new Set(targets.filter((t) => t.ref.type === 'schema').map((t) => t.ref.name));
      const tables = targets.filter((t) => t.ref.type === 'table').map((t) => ({ schema: t.ref.schema ?? '', name: t.ref.name }));
      setColumns((prev) =>
        Object.fromEntries(
          Object.entries(prev).filter(([k]) => {
            const [, , sch, name] = k.slice(key.length).split('|');
            return !refreshedSchemas.has(sch) && !tables.some((t) => t.schema === sch && t.name === name);
          }),
        ),
      );
      for (const tbl of tables) {
        if (expanded[`${key}|tbl|${tbl.schema}|${tbl.name}`]) loadColumns(tbl);
      }
      await loadTree(conn, true);
    } catch (err) {
      setNodeErrors((prev) => ({ ...prev, ...Object.fromEntries(ids.map((id) => [id, String(err)])) }));
    } finally {
      setBusyNodes((prev) => Object.fromEntries(Object.entries(prev).filter(([id]) => !ids.includes(id))));
    }
  };

  /** 노드 우클릭: 선택 밖의 노드면 그 노드만 선택한다 */
  const contextSelect = (id: string, ref: ObjRef): { id: string; ref: ObjRef }[] => {
    if (selected[id]) return Object.entries(selected).filter(([i]) => i.startsWith(`${key}|`)).map(([i, r]) => ({ id: i, ref: r }));
    anchorRef.current = id;
    setSelected({ [id]: ref });
    return [{ id, ref }];
  };

  /* ---- 우클릭 메뉴 */
  const copyText = (s: string) => navigator.clipboard?.writeText(s);
  const refreshItem = (): MenuItem => ({ label: t('tree.refreshAll'), icon: RefreshCw, disabled: refreshing, onSelect: refresh });
  /** 선택한 노드(우클릭한 노드)의 캐시만 갱신 */
  const refreshObjectItem = (targets: { id: string; ref: ObjRef }[]): MenuItem => ({
    label: targets.length > 1 ? t('tree.refreshSelected', { n: targets.length }) : t('tree.refreshObject'),
    icon: RefreshCw,
    disabled: refreshing || targets.some((x) => busyNodes[x.id]),
    onSelect: () => refreshObjects(targets),
  });
  const openMenu = (e: React.MouseEvent, title: string, items: MenuItem[]) => {
    e.preventDefault();
    e.stopPropagation();
    setTreeMenu({ x: e.clientX, y: e.clientY, title, items });
  };
  const copyNameItems = (schema: string, name: string): MenuItem[] => [
    { label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(name) },
    { label: t('ctx.copyQualifiedName'), onSelect: () => copyText(`${schema}.${name}`) },
  ];
  const tableMenu = (e: React.MouseEvent, tbl: TreeTable, id: string, ref: ObjRef) =>
    openMenu(e, `${tbl.is_view ? 'VIEW' : 'TABLE'} ${tbl.schema}.${tbl.name}`, [
      { label: t('ctx.quickQuery'), icon: Play, shortcut: t('ctx.doubleClick'), onSelect: () => onTableDoubleClick(tbl.name, conn) },
      { label: t('tabledef.open'), icon: TableProperties, onSelect: () => onTableOpen({ schema: tbl.schema, name: tbl.name }, conn) },
      'separator',
      ...copyNameItems(tbl.schema, tbl.name),
      'separator',
      refreshObjectItem(contextSelect(id, ref)),
      refreshItem(),
    ]);
  const routineMenu = (e: React.MouseEvent, r: TreeRoutine, id: string, ref: ObjRef) =>
    openMenu(e, `${r.is_function ? 'FUNCTION' : 'PROCEDURE'} ${r.schema}.${r.name}`, [
      {
        label: t('ctx.openDefinition'),
        icon: FileCode,
        shortcut: t('ctx.doubleClick'),
        onSelect: () => onRoutineOpen({ schema: r.schema, name: r.name, is_function: r.is_function }, conn),
      },
      'separator',
      ...copyNameItems(r.schema, r.name),
      'separator',
      refreshObjectItem(contextSelect(id, ref)),
      refreshItem(),
    ]);
  const plainMenu = (e: React.MouseEvent, title: string, name?: string, extra: MenuItem[] = []) =>
    openMenu(e, title, [
      ...(name ? [{ label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(name) }, 'separator' as const] : []),
      ...extra,
      refreshItem(),
    ]);
  /** 폴더(tables/views/...)는 그 스키마 전체를 갱신한다 */
  const folderMenu = (e: React.MouseEvent, label: string, sch: TreeSchema) =>
    plainMenu(e, label, undefined, [refreshObjectItem([schemaTarget(sch)])]);
  const schemaKeyOf = (sch: TreeSchema) => sch.key ?? sch.name;
  const schemaTarget = (sch: TreeSchema) => ({
    id: `${key}|sch|${sch.name}`,
    ref: { type: 'schema' as const, schema_key: schemaKeyOf(sch), name: sch.name },
  });

  /** 선택/갱신 중/오류 표시용 행 클래스와 아이콘 */
  const selClass = (id: string) => (selected[id] ? 'bg-jb-accent/25' : 'hover:bg-jb-hover');
  const nodeBadge = (id: string) =>
    busyNodes[id] ? (
      <Loader2 className="w-3 h-3 shrink-0 animate-spin text-jb-muted" />
    ) : nodeErrors[id] ? (
      <span title={t('tree.refreshFailed', { error: nodeErrors[id] })} className="shrink-0">
        <AlertCircle className="w-3 h-3 text-jb-error" />
      </span>
    ) : null;
  // 커넥션 끊기: 열린 연결이 있을 때만
  const disconnectItem = (): MenuItem => ({
    label: t('conn.disconnect'),
    icon: Unplug,
    disabled: !onDisconnect || rootState !== 'connected',
    onSelect: () => onDisconnect?.(conn),
  });

  // 루트만 기본 펼침. 검색 중에는 일치 항목이 있는 스키마/폴더를 펼쳐 보여 준다(forced)
  const isOpen = (nodeId: string, forced = false) => (q && forced) || (expanded[nodeId] ?? defaultOpen(nodeId));

  /** 검색어와 일치하는 부분 강조 */
  const mark = (name: string) => {
    if (!q) return name;
    const i = name.toLowerCase().indexOf(q);
    if (i < 0) return name;
    return (
      <>
        {name.slice(0, i)}
        <span className="bg-jb-accent/40 text-jb-text rounded-sm">{name.slice(i, i + q.length)}</span>
        {name.slice(i + q.length)}
      </>
    );
  };

  const renderTable = (tbl: TreeTable, sch: TreeSchema) => {
    const nodeId = `${key}|tbl|${tbl.schema}|${tbl.name}`;
    const colState = columns[`${key}|col|${tbl.schema}|${tbl.name}`];
    const open = !!expanded[nodeId];
    const ref: ObjRef = { type: 'table', schema_key: schemaKeyOf(sch), name: tbl.name, schema: tbl.schema };
    visibleNodes.push({ id: nodeId, ref });
    return (
      <div key={`${tbl.schema}.${tbl.name}`}>
        <div
          data-node-id={nodeId}
          onClick={(e) => onNodeClick(e, nodeId, ref, () => toggleTable(tbl))}
          onDoubleClick={() => onTableDoubleClick(tbl.name, conn)}
          onContextMenu={(e) => tableMenu(e, tbl, nodeId, ref)}
          className={`flex items-center justify-between px-1.5 py-0.5 rounded cursor-pointer group ${selClass(nodeId)}`}
        >
          <div className="flex items-center space-x-1.5 min-w-0">
            {open ? <ChevronDown className="w-3 h-3 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3 h-3 shrink-0 text-jb-muted" />}
            {tbl.is_view ? <Eye className="w-3.5 h-3.5 shrink-0 text-purple-400" /> : <Table2 className="w-3.5 h-3.5 shrink-0 text-cyan-400" />}
            <span className="font-semibold text-jb-text group-hover:text-jb-accent truncate">{mark(tbl.name)}</span>
            {nodeBadge(nodeId)}
          </div>
          {colState?.status === 'ok' && <span className="ml-2 shrink-0 text-[10px] text-jb-muted">{colState.columns.length}</span>}
        </div>

        {open && (
          <div className="ml-4 pl-1 border-l border-jb-border/40 space-y-0.5 mt-0.5">
            {!colState || colState.status === 'loading' ? (
              <div className="flex items-center space-x-1 px-1 text-[10px] text-jb-muted">
                <Loader2 className="w-3 h-3 shrink-0 animate-spin" />
                <span>{t('tree.loading')}</span>
              </div>
            ) : colState.status === 'error' ? (
              <TruncatedError text={colState.error} className="px-1 text-[10px] text-jb-error" />
            ) : (
              colState.columns.map((col) => (
                <div
                  key={col.name}
                  data-node-id={`${nodeId}|${col.name}`}
                  // 컬럼 선택: 갱신 대상은 그 테이블
                  onClick={(e) => selectNode(e, `${nodeId}|${col.name}`, ref)}
                  onContextMenu={(e) =>
                    openMenu(e, `COLUMN ${tbl.name}.${col.name}`, [
                      { label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(col.name) },
                      { label: t('ctx.copyQualifiedName'), onSelect: () => copyText(`${tbl.name}.${col.name}`) },
                    ])
                  }
                  className={`flex items-center justify-between px-1 py-0.5 rounded text-[10px] ${selClass(`${nodeId}|${col.name}`)}`}
                >
                  <div className="flex items-center space-x-1 min-w-0 text-jb-text">
                    {col.is_pk ? (
                      <Key className="w-3 h-3 text-jb-key shrink-0" />
                    ) : (
                      <span className="w-3 shrink-0 text-center text-jb-muted">·</span>
                    )}
                    <span className={col.is_pk ? 'text-jb-key font-semibold truncate' : 'truncate'}>{col.name}</span>
                  </div>
                  <span className="text-[9px] text-jb-muted ml-2 shrink-0">{col.type_name}</span>
                </div>
              ))
            )}
          </div>
        )}
      </div>
    );
  };

  /** 폴더(tables/views/procedures/synonyms) 머리글: 펼침 화살표, 폴더 아이콘, "이름 (개수)" */
  const folderHeader = (folderId: string, label: string, icon: string, count: number, sch: TreeSchema) => (
    <div
      onClick={() => toggle(folderId)}
      onContextMenu={(e) => folderMenu(e, label, sch)}
      className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
    >
      {isOpen(folderId, true) ? <ChevronDown className="w-3 h-3 shrink-0" /> : <ChevronRight className="w-3 h-3 shrink-0" />}
      <Folder className={`w-3.5 h-3.5 shrink-0 ${icon}`} />
      <span className="truncate">
        {label} ({count})
      </span>
    </div>
  );

  const renderFolder = (folderId: string, label: string, icon: string, all: TreeTable[], sch: TreeSchema) => {
    const tables = all.filter((x) => hit(x.name));
    if (tables.length === 0) return null;
    return (
      <div>
        {folderHeader(folderId, label, icon, tables.length, sch)}
        {isOpen(folderId, true) && (
          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">{tables.map((tbl) => renderTable(tbl, sch))}</div>
        )}
      </div>
    );
  };

  const renderRoutines = (folderId: string, all: TreeRoutine[], sch: TreeSchema) => {
    const routines = all.filter((r) => hit(r.name));
    if (routines.length === 0) return null;
    return (
      <div>
        {folderHeader(folderId, t('tree.routines'), 'text-orange-400/80', routines.length, sch)}
        {isOpen(folderId, true) && (
          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
            {routines.map((r) => {
              // 펼침: 파라미터 목록 (캐시에 함께 적재되어 있어 DB 왕복 없음). 더블클릭: 정의를 새 탭에
              const nodeId = `${folderId}|${r.schema}|${r.name}`;
              const open = !!expanded[nodeId];
              const params = r.params ?? [];
              const args = params.filter((p) => p.mode !== 'RETURN');
              const ret = params.find((p) => p.mode === 'RETURN');
              const ref: ObjRef = { type: 'routine', schema_key: schemaKeyOf(sch), name: r.name };
              visibleNodes.push({ id: nodeId, ref });
              return (
                <div key={`${r.schema}.${r.name}`}>
                  <div
                    data-node-id={nodeId}
                    onClick={(e) => onNodeClick(e, nodeId, ref, () => toggle(nodeId))}
                    onDoubleClick={() => onRoutineOpen({ schema: r.schema, name: r.name, is_function: r.is_function }, conn)}
                    onContextMenu={(e) => routineMenu(e, r, nodeId, ref)}
                    title={`${r.is_function ? 'FUNCTION' : 'PROCEDURE'} ${r.schema}.${r.name}${r.valid ? '' : ` (${t('tree.invalid')})`}\n${t('tree.routineOpenHint')}`}
                    className={`flex items-center justify-between px-1.5 py-0.5 rounded cursor-pointer group ${selClass(nodeId)}`}
                  >
                    <div className="flex items-center space-x-1.5 min-w-0">
                      {open ? <ChevronDown className="w-3 h-3 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3 h-3 shrink-0 text-jb-muted" />}
                      {r.is_function ? (
                        <SquareFunction className="w-3.5 h-3.5 text-orange-400 shrink-0" />
                      ) : (
                        <Workflow className="w-3.5 h-3.5 text-jb-icon shrink-0" />
                      )}
                      <span className={`font-semibold truncate group-hover:text-jb-accent ${r.valid ? 'text-jb-text' : 'text-jb-error line-through'}`}>{mark(r.name)}</span>
                      {!r.valid && <AlertCircle className="w-3 h-3 text-jb-error shrink-0" />}
                      {nodeBadge(nodeId)}
                    </div>
                    {r.params && <span className="ml-2 shrink-0 text-[10px] text-jb-muted">{args.length}</span>}
                  </div>

                  {open && (
                    <div className="ml-4 pl-1 border-l border-jb-border/40 space-y-0.5 mt-0.5">
                      {!r.params ? (
                        <div className="px-1 text-[10px] text-jb-muted">{t('tree.paramsUnknown')}</div>
                      ) : args.length === 0 && !ret ? (
                        <div className="px-1 text-[10px] text-jb-muted">{t('tree.noParams')}</div>
                      ) : null}
                      {args.map((p) => (
                        <div key={p.name} className="flex items-center justify-between px-1 py-0.5 hover:bg-jb-hover rounded text-[10px]">
                          <div className="flex items-center space-x-1 min-w-0 text-jb-text">
                            <span className="w-11 shrink-0 text-[9px] font-semibold text-sky-400">{p.mode}</span>
                            <span className="truncate">{p.name}</span>
                            {p.has_default && <span className="text-[9px] text-jb-muted">{t('tree.paramDefault')}</span>}
                          </div>
                          <span className="text-[9px] text-jb-muted ml-2 shrink-0">{p.data_type}</span>
                        </div>
                      ))}
                      {ret && (
                        <div className="flex items-center justify-between px-1 py-0.5 hover:bg-jb-hover rounded text-[10px]">
                          <div className="flex items-center space-x-1 text-orange-300">
                            <CornerDownLeft className="w-3 h-3 shrink-0" />
                            <span className="font-semibold">RETURN</span>
                          </div>
                          <span className="text-[9px] text-jb-muted ml-2 shrink-0">{ret.data_type}</span>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  };

  const renderSequences = (folderId: string, all: TreeSequence[], sch: TreeSchema) => {
    const sequences = all.filter((s) => hit(s.name));
    if (sequences.length === 0) return null;
    // 시퀀스는 개별 조회가 없어 선택·갱신은 스키마 단위로 한다
    const { ref } = schemaTarget(sch);
    return (
      <div>
        {folderHeader(folderId, t('tree.sequences'), 'text-jb-icon', sequences.length, sch)}
        {isOpen(folderId, true) && (
          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
            {sequences.map((s) => {
              const nodeId = `${folderId}|${s.schema}|${s.name}`;
              const range = [s.min_value, s.max_value].some((v) => v != null) ? `${s.min_value ?? ''} ~ ${s.max_value ?? ''}` : '';
              return (
                <div
                  key={`${s.schema}.${s.name}`}
                  onClick={(e) => selectNode(e, nodeId, ref)}
                  onContextMenu={(e) =>
                    openMenu(e, `SEQUENCE ${s.schema}.${s.name}`, [...copyNameItems(s.schema, s.name), 'separator', refreshItem()])
                  }
                  title={[
                    `SEQUENCE ${s.schema}.${s.name}`,
                    `INCREMENT BY ${s.increment_by}`,
                    range && `${t('tree.seqRange')}: ${range}`,
                    s.last_value != null && `${t('tree.seqLast')}: ${s.last_value}`,
                    s.cache_size != null && `CACHE ${s.cache_size}`,
                    s.cycle ? 'CYCLE' : 'NOCYCLE',
                  ]
                    .filter(Boolean)
                    .join('\n')}
                  className={`flex items-center justify-between pl-[18px] pr-1.5 py-0.5 rounded cursor-default ${selClass(nodeId)}`}
                >
                  <div className="flex items-center space-x-1.5 min-w-0">
                    <ListOrdered className="w-3.5 h-3.5 text-jb-icon shrink-0" />
                    <span className="font-semibold text-jb-text truncate">{mark(s.name)}</span>
                  </div>
                  {s.last_value != null && <span className="text-[9px] text-jb-muted ml-2 truncate max-w-[45%] shrink-0 font-mono">{s.last_value}</span>}
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  };

  const renderSynonyms = (folderId: string, all: TreeSynonym[], sch: TreeSchema) => {
    // 시노님은 이름 또는 대상(OWNER.NAME)으로 찾는다
    const synonyms = all.filter((s) => hit(s.name) || hit(`${s.target_owner}.${s.target_name}`));
    if (synonyms.length === 0) return null;
    return (
      <div>
        {folderHeader(folderId, t('tree.synonyms'), 'text-teal-400/80', synonyms.length, sch)}
        {isOpen(folderId, true) && (
          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
            {synonyms.map((s) => {
              // 시노님은 개별 조회가 없어 그 스키마의 시노님 목록 전체를 다시 읽는다
              const nodeId = `${folderId}|${s.owner}|${s.name}`;
              const ref: ObjRef = { type: 'synonym', schema_key: schemaKeyOf(sch), name: s.name };
              visibleNodes.push({ id: nodeId, ref });
              return (
              <div
                key={`${s.owner}.${s.name}`}
                data-node-id={nodeId}
                onClick={(e) => selectNode(e, nodeId, ref)}
                onContextMenu={(e) =>
                  openMenu(e, `SYNONYM ${s.owner}.${s.name}`, [
                    ...copyNameItems(s.owner, s.name),
                    { label: t('ctx.copyTarget'), onSelect: () => copyText(`${s.target_owner}.${s.target_name}`) },
                    'separator',
                    refreshObjectItem(contextSelect(nodeId, ref)),
                    refreshItem(),
                  ])
                }
                title={`${s.owner === 'PUBLIC' ? 'PUBLIC SYNONYM' : 'SYNONYM'} ${s.owner}.${s.name} → ${s.target_owner}.${s.target_name}`}
                className={`flex items-center justify-between pl-[18px] pr-1.5 py-0.5 rounded cursor-default ${selClass(nodeId)}`}
              >
                <div className="flex items-center space-x-1.5 min-w-0">
                  <Link2 className="w-3.5 h-3.5 text-teal-400 shrink-0" />
                  <span className="font-semibold text-jb-text truncate">{mark(s.name)}</span>
                  {s.owner === 'PUBLIC' && <span className="text-[9px] text-jb-muted">PUBLIC</span>}
                  {nodeBadge(nodeId)}
                </div>
                <span className="text-[9px] text-jb-muted ml-2 truncate max-w-[45%] shrink-0">
                  {s.target_owner}.{s.target_name}
                </span>
              </div>
              );
            })}
          </div>
        )}
      </div>
    );
  };

  return (
          <div key={conn.id}>
            <div
              data-conn-root={conn.id}
              aria-selected={selConns.includes(conn.id)}
              onClick={(e) => {
                // Ctrl/⌘+클릭, Shift+클릭은 접속 여러 개 선택만 한다
                if (selectRoot(e, conn.id)) return;
                // 다른 접속을 누르면 그 접속의 탭으로 에디터를 바꾸고 펼친다. 현재 접속은 펼치기/접기
                if (!isCurrent && onOpenConnection) onOpenConnection(conn);
                else toggle(rootId);
              }}
              onContextMenu={(e) =>
                onDisconnect && multiSelected && selConns.includes(conn.id)
                  ? openMenu(e, t('conn.selectedCount', { n: selConns.length }), [
                      { label: t('conn.disconnectSelected', { n: selConns.length }), icon: Unplug, onSelect: () => void disconnectSelected() },
                      { label: t('conn.clearSelection'), onSelect: () => setSelConns([]) },
                    ])
                  : onDisconnect
                  ? openMenu(e, conn.name, [
                      { label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(conn.name) },
                      'separator',
                      refreshItem(),
                      disconnectItem(),
                    ])
                  : plainMenu(e, conn.name, conn.name)
              }
              aria-current={isCurrent ? 'true' : undefined}
              className={`group/root relative flex items-center space-x-1 pl-2.5 pr-1.5 py-1 rounded cursor-pointer text-jb-text font-semibold ${
                multiSelected && selConns.includes(conn.id)
                  ? 'bg-jb-accent/30 hover:bg-jb-accent/40'
                  : isCurrent && roots.length > 1
                    ? 'bg-jb-accent/15 hover:bg-jb-accent/25'
                    : 'hover:bg-jb-hover'
              }`}
            >
              {/* 접속 환경 색 막대 (운영·스테이징·개발·로컬). 환경 이름은 마우스를 올리면 */}
              <span
                title={envLabel(conn)}
                className="absolute left-0 top-0.5 bottom-0.5 w-[3px]"
                style={{ backgroundColor: conn.environment.primary_color }}
              />
              <span
                onClick={(e) => {
                  e.stopPropagation();
                  // 접속하지 않은 접속은 펼치면 접속한다 (행 클릭과 같다)
                  if (!live && onOpenConnection) onOpenConnection(conn);
                  else toggle(rootId);
                }}
                className="shrink-0 flex"
              >
                {live && isOpen(rootId, true) ? <ChevronDown className="w-3.5 h-3.5 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3.5 h-3.5 shrink-0 text-jb-muted" />}
              </span>
              {/* 접속 상태를 아이콘 색으로: 연결됨 녹색, 연결 중 파랑(깜빡임), 실패 빨강, 끊김·미연결 회색 */}
              <Server
                className={`w-3.5 h-3.5 shrink-0 ${
                  rootState === 'connected'
                    ? 'text-jb-success'
                    : rootState === 'connecting'
                      ? 'text-jb-accent motion-safe:animate-pulse'
                      : rootState === 'error'
                        ? 'text-jb-error'
                        : 'text-jb-muted'
                }`}
                role="img"
                aria-label={t(`conn.state.${rootState === 'none' ? 'disconnected' : rootState}`)}
              />
              <span className="truncate" title={t(`conn.state.${rootState === 'none' ? 'disconnected' : rootState}`)}>
                {conn.name}
              </span>
              {/* 숨어 있을 때는 클릭을 받지 않는다 (행 클릭 = 접속 전환). space-x 의 여백보다 오른쪽 정렬이 우선 */}
              {live && <span className="!ml-auto pl-1 flex items-center opacity-0 pointer-events-none group-hover/root:opacity-100 group-hover/root:pointer-events-auto focus-within:opacity-100 focus-within:pointer-events-auto">
                <button
                  title={t('tree.expandAll')}
                  aria-label={t('tree.expandAll')}
                  onClick={(e) => {
                    e.stopPropagation();
                    expandTree(conn);
                  }}
                  className="p-0.5 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover"
                >
                  <ChevronsUpDown className="w-3 h-3" />
                </button>
                <button
                  title={t('tree.collapseAll')}
                  aria-label={t('tree.collapseAll')}
                  onClick={(e) => {
                    e.stopPropagation();
                    collapseTree(conn);
                  }}
                  className="p-0.5 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover"
                >
                  <ChevronsDownUp className="w-3 h-3" />
                </button>
              </span>}
            </div>

            {live && isOpen(rootId, true) && (
              <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                {conn.login_required ? (
                  // 비밀번호·키 입력 전: 캐시를 읽지 않는다 (입력 창에서 접속하면 트리를 읽는다)
                  <div className="px-1.5 py-1 text-jb-muted">{t('tree.loginRequired')}</div>
                ) : !tree || tree.status === 'loading' ? (
                  <div className="flex items-center space-x-1.5 px-1.5 py-1 text-jb-muted">
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    <span>{t('tree.loading')}</span>
                  </div>
                ) : tree.status === 'error' ? (
                  <div className="px-1.5 py-1 space-y-1">
                    <div className="flex items-center space-x-1.5 min-w-0 text-jb-error">
                      <AlertCircle className="w-3.5 h-3.5 shrink-0" />
                      <TruncatedError text={t('tree.error', { error: localizeServerNote(tree.error, t) })} className="flex-1" />
                    </div>
                    <button onClick={refresh} className="px-2 py-0.5 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover">
                      {t('tree.retry')}
                    </button>
                  </div>
                ) : tree.schemas.every((s) => s.tables.length === 0 && !s.routines?.length && !s.synonyms?.length && !s.sequences?.length) ? (
                  <div className="px-1.5 py-1 text-jb-muted">{t('tree.empty')}</div>
                ) : (
                  tree.schemas.map((sch) => {
                    const { id: schemaId, ref: schemaRef } = schemaTarget(sch);
                    if (q && matchCount(sch) === 0) return null;
                    visibleNodes.push({ id: schemaId, ref: schemaRef });
                    return (
                      <div key={sch.name}>
                        <div
                          onClick={(e) => onNodeClick(e, schemaId, schemaRef, () => toggle(schemaId))}
                          onContextMenu={(e) =>
                            plainMenu(e, `SCHEMA ${sch.name}`, sch.name, [refreshObjectItem(contextSelect(schemaId, schemaRef))])
                          }
                          className={`flex items-center space-x-1 px-1.5 py-0.5 rounded cursor-pointer text-jb-muted hover:text-jb-text ${selClass(schemaId)}`}
                        >
                          {isOpen(schemaId, true) ? <ChevronDown className="w-3 h-3 shrink-0" /> : <ChevronRight className="w-3 h-3 shrink-0" />}
                          <Folder className="w-3.5 h-3.5 shrink-0 text-jb-icon" />
                          <span
                            className="font-medium text-jb-text truncate"
                            title={sch.loaded_at_ms ? t('tree.cachedAt', { time: new Date(sch.loaded_at_ms).toLocaleString() }) : undefined}
                          >
                            {sch.name}
                          </span>
                          {sch.error && <AlertCircle className="w-3 h-3 text-jb-error shrink-0" />}
                          {nodeBadge(schemaId)}
                        </div>
                        {isOpen(schemaId) && sch.error && (
                          <TruncatedError text={sch.error} className="ml-6 mt-0.5 text-[10px] text-jb-error" />
                        )}
                        {isOpen(schemaId) && !sch.error && sch.tables.length === 0 && !sch.routines?.length && !sch.synonyms?.length && !sch.sequences?.length && (
                          <div className="ml-6 mt-0.5 text-[10px] text-jb-muted">{t('tree.noObjects')}</div>
                        )}
                        {isOpen(schemaId, true) && (
                          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                            {renderFolder(`${schemaId}|tables`, t('tree.tables'), 'text-blue-400/80', sch.tables.filter((x) => !x.is_view), sch)}
                            {renderFolder(`${schemaId}|views`, t('tree.views'), 'text-purple-400/80', sch.tables.filter((x) => x.is_view), sch)}
                            {renderRoutines(`${schemaId}|routines`, sch.routines ?? [], sch)}
                            {renderSynonyms(`${schemaId}|synonyms`, sch.synonyms ?? [], sch)}
                            {renderSequences(`${schemaId}|sequences`, sch.sequences ?? [], sch)}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            )}
          </div>
  );
  };

  return (
    <aside data-find-scope className="w-full bg-jb-panel border-r border-jb-border flex flex-col h-full select-none text-xs">
      {/* 사이드바 헤더 (Database Explorer) */}
      <div className="h-9 px-3 flex items-center justify-between border-b border-jb-border bg-jb-header font-medium text-jb-text">
        <div className="flex items-center space-x-1.5">
          <span className="font-semibold tracking-tight text-xs">{t('sidebar.title')}</span>
        </div>
        <div className="flex items-center space-x-1 text-jb-muted">
          <button title={t('sidebar.addDataSource')} onClick={onAddConnection} className="p-1 hover:text-jb-text hover:bg-jb-hover rounded">
            <Plus className="w-3.5 h-3.5" />
          </button>
          <button title={t('sidebar.cacheManager')} onClick={onOpenCacheManager} disabled={!conn} className="p-1 hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40">
            <Archive className="w-3.5 h-3.5" />
          </button>
          <button title={t('sidebar.refresh')} onClick={refresh} disabled={!conn || refreshing} className="p-1 hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40">
            <RefreshCw className={`w-3.5 h-3.5 ${refreshing || tree?.status === 'loading' ? 'animate-spin' : ''}`} />
          </button>
        </div>
      </div>

      {/* 접속 선택 (한 줄): 왼쪽 환경 색 막대, 연결 상태 점, 이름(입력으로 검색). 편집·끊기는 마우스를 올리면 진하게.
          막대·점·이름에 마우스를 올리면 환경 배지·접속 이름·URL 을 팝업으로 (검색 중에는 띄우지 않는다) */}
      <div
        ref={connTip.ref}
        data-testid="active-connection-row"
        className="group/active flex items-center gap-1.5 pl-2 pr-1 py-1 border-b border-jb-border bg-jb-panel border-l-[3px]"
        style={{ borderLeftColor: conn ? conn.environment.primary_color : 'transparent' }}
      >
        <div
          // 왼쪽 막대(테두리 3px)까지 마우스 영역에 넣는다
          className="flex-1 min-w-0 flex items-center gap-1.5 self-stretch -ml-[11px] pl-[11px]"
          onMouseEnter={(e) => {
            // 검색 입력 중(목록 펼침)에는 띄우지 않는다
            if (conn && !e.currentTarget.contains(document.activeElement)) connTip.show();
          }}
          onMouseLeave={connTip.hideSoon}
          onFocusCapture={connTip.hide}
        >
          {(() => {
            const st = connState === 'none' ? 'disconnected' : connState;
            const dot =
              connState === 'connected'
                ? 'bg-jb-success'
                : connState === 'connecting'
                  ? 'bg-jb-accent motion-safe:animate-pulse'
                  : connState === 'error'
                    ? 'bg-jb-error'
                    : 'bg-jb-muted';
            return conn ? (
              <span role="img" aria-label={t(`conn.state.${st}`)} data-testid="active-connection-state" className={`w-2 h-2 rounded-full shrink-0 ${dot}`} />
            ) : null;
          })()}
          <ConnectionCombobox connections={connections} groups={groups} current={conn} onSelect={onSelectConnection} />
        </div>
        <div className="flex items-center shrink-0 opacity-40 group-hover/active:opacity-100 focus-within:opacity-100 transition-opacity">
          <button
            title={t('sidebar.editDataSource')}
            aria-label={t('sidebar.editDataSource')}
            disabled={!conn}
            onClick={() => conn && onEditConnection(conn)}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40"
          >
            <Pencil className="w-3.5 h-3.5" />
          </button>
          {onDisconnect && (
            <button
              title={multiSelected ? t('conn.disconnectSelected', { n: selConns.length }) : `${t('conn.disconnect')} — ${t('conn.disconnectTitle')}`}
              aria-label={t('conn.disconnect')}
              disabled={!canDisconnect}
              onClick={disconnect}
              className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40"
            >
              <Unplug className="w-3.5 h-3.5" />
            </button>
          )}
        </div>
      </div>

      {conn &&
        connTip.render(
          <div className="space-y-1">
            <div className="flex items-center gap-1.5 min-w-0">
              <span
                className="shrink-0 px-1.5 py-px rounded-sm text-[9px] font-bold tracking-wide"
                style={{ backgroundColor: conn.environment.primary_color, color: readableTextOn(conn.environment.primary_color) }}
              >
                {envLabel(conn)}
              </span>
              <span className="font-semibold break-words min-w-0">{conn.name}</span>
            </div>
            <div className="font-mono text-jb-muted break-all">{conn.connection_url}</div>
            {/* 상태 점의 뜻 (점에는 따로 툴팁을 두지 않는다) */}
            <div className="text-jb-muted">{t(`conn.state.${connState === 'none' ? 'disconnected' : connState}`)}</div>
          </div>,
          'active-connection-tip',
        )}

      {/* 오브젝트 트리 검색 (이름 부분 일치) */}
      {conn && (
        <div className="px-2 py-1.5 border-b border-jb-border bg-jb-panel">
          <div className="relative flex items-center">
            <Search className="absolute left-1.5 w-3.5 h-3.5 shrink-0 text-jb-muted pointer-events-none" />
            <input
              data-find-input
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape') setFilter('');
              }}
              placeholder={t('tree.searchPlaceholder')}
              spellCheck={false}
              className="w-full bg-jb-bg border border-jb-border text-jb-text text-[11px] rounded pl-6 pr-6 py-1 focus:outline-none focus:border-jb-accent font-mono"
            />
            {filter && (
              <button
                title={t('tree.searchClear')}
                onClick={() => setFilter('')}
                className="absolute right-1 p-0.5 text-jb-muted hover:text-jb-text rounded"
              >
                <X className="w-3 h-3 shrink-0" />
              </button>
            )}
          </div>
          {q && anyLoaded && (
            <div className="mt-1 text-[10px] text-jb-muted">
              {totalMatches > 0 ? t('tree.searchMatches', { n: totalMatches }) : t('tree.searchNone')}
            </div>
          )}
        </div>
      )}

      {/* 트리 도구: 모든 트리 펼치기/접기, 에디터와 동기화, 활성 DB만, 그룹 */}
      {roots.length > 0 && (
        <div className="px-2 py-1 border-b border-jb-border bg-jb-panel flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[10px] text-jb-muted">
          <button
            title={t('tree.expandAllTrees')}
            aria-label={t('tree.expandAllTrees')}
            onClick={() => {
              roots.forEach(expandTree);
              if (groupSections) setExpanded((prev) => ({ ...prev, ...Object.fromEntries(groupSections.map((s) => [groupNodeId(s.name), true])) }));
            }}
            className="p-0.5 rounded hover:text-jb-text hover:bg-jb-hover"
          >
            <ChevronsUpDown className="w-3.5 h-3.5" />
          </button>
          <button
            title={t('tree.collapseAllTrees')}
            aria-label={t('tree.collapseAllTrees')}
            onClick={() => roots.forEach(collapseTree)}
            className="p-0.5 rounded hover:text-jb-text hover:bg-jb-hover"
          >
            <ChevronsDownUp className="w-3.5 h-3.5" />
          </button>
          {/* 에디터와 동기화: 누를 때마다 켜고 끈다. 켜져 있으면 accent 색 */}
          <button
            title={t('tree.syncEditorTitle')}
            aria-label={t('tree.syncEditor')}
            aria-pressed={syncEditor}
            data-testid="tree-sync-editor"
            onClick={() => setEditor({ ...settings.editor, treeSyncEditor: !syncEditor })}
            className={`p-0.5 rounded ${syncEditor ? 'text-jb-accent bg-jb-accent/20 hover:bg-jb-accent/30' : 'hover:text-jb-text hover:bg-jb-hover'}`}
          >
            <ArrowLeftRight className="w-3.5 h-3.5" />
          </button>
          <label className="flex items-center gap-1 cursor-pointer ml-auto" title={t('tree.activeOnlyTitle')}>
            <input
              type="checkbox"
              checked={connectedOnly}
              data-testid="tree-active-only"
              onChange={(e) => setEditor({ ...settings.editor, treeConnectedOnly: e.target.checked })}
            />
            <span className="whitespace-nowrap">{t('tree.activeOnly')}</span>
          </label>
          <label className="flex items-center gap-1 cursor-pointer" title={t('tree.byGroupTitle')}>
            <input
              type="checkbox"
              checked={byGroup}
              data-testid="tree-by-group"
              onChange={(e) => setEditor({ ...settings.editor, treeByGroup: e.target.checked })}
            />
            <span className="whitespace-nowrap">{t('tree.byGroup')}</span>
          </label>
        </div>
      )}

      {/* 데이터베이스 객체 트리: 선택된 접속과 동기화 */}
      <div
        ref={treeBoxRef}
        // 트리에 포커스가 있을 때: Ctrl+A 접속 전체 선택, Esc 선택 해제 (전역 단축키보다 먼저 처리)
        tabIndex={0}
        data-local-keys="Ctrl+A"
        onKeyDown={(e) => {
          if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'a') {
            e.preventDefault();
            setSelConns(roots.map((c) => c.id));
            connAnchor.current = roots[0]?.id ?? null;
          } else if (e.key === 'Escape' && selConns.length > 0) {
            setSelConns([]);
          }
        }}
        className="flex-1 overflow-y-auto p-1.5 space-y-0.5 font-mono text-[11px] text-jb-text outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-jb-accent"
      >
        {groupSections
          ? groupSections.map((s) => {
              const gid = groupNodeId(s.name);
              // 검색 중에는 펼쳐서 결과를 보여 준다
              const open = !!q || (expanded[gid] ?? true);
              return (
                <div key={gid} data-tree-group={s.name ?? ''}>
                  <div
                    role="button"
                    aria-expanded={open}
                    onClick={() => setExpanded((prev) => ({ ...prev, [gid]: !open }))}
                    className="flex items-center space-x-1 pl-1 pr-1.5 py-1 rounded cursor-pointer text-jb-text font-semibold hover:bg-jb-hover"
                  >
                    {open ? <ChevronDown className="w-3.5 h-3.5 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3.5 h-3.5 shrink-0 text-jb-muted" />}
                    <Folder className="w-3.5 h-3.5 shrink-0 text-jb-icon" />
                    <span className="truncate">{s.name ?? t('group.ungrouped')}</span>
                    <span className="!ml-auto pl-1 shrink-0 text-[10px] font-normal text-jb-muted">{s.items.length}</span>
                  </div>
                  {open && (
                    <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                      {s.items.map((c) => renderTree(c, rootStateOf(c)))}
                    </div>
                  )}
                </div>
              );
            })
          : roots.map((c) => renderTree(c, rootStateOf(c)))}
      </div>

      {treeMenu && <ContextMenu {...treeMenu} onClose={() => setTreeMenu(null)} />}
    </aside>
  );
};
