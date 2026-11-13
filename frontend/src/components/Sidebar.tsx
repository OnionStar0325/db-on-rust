import React, { useEffect, useMemo, useRef, useState } from 'react';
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
  Plug,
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
} from 'lucide-react';
import { ContextMenu, ContextMenuState, MenuItem } from './ContextMenu';
import { ConnState, ConnectionProfile } from '../types';
import { useI18n } from '../i18n';
import { dbKindFromUrl } from '../utils/dbKind';
import { buildSections, flattenSections } from '../utils/groups';

interface SidebarProps {
  connections: ConnectionProfile[];
  currentConnection: ConnectionProfile | null;
  onSelectConnection: (conn: ConnectionProfile) => void;
  onTableDoubleClick: (tableName: string) => void;
  /** 프로시저/함수 더블클릭: 정의를 새 탭에 연다 */
  onRoutineOpen: (r: { schema: string; name: string; is_function: boolean }) => void;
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
  onDisconnect?: (conn: ConnectionProfile) => void;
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
interface TreeSchema {
  name: string;
  tables: TreeTable[];
  /** 지원하지 않는 DB 나 이전 서버 응답에서는 없음 */
  routines?: TreeRoutine[];
  synonyms?: TreeSynonym[];
  error?: string | null;
  loaded_at_ms?: number;
}
interface TreeColumn {
  name: string;
  type_name: string;
  is_pk: boolean;
  nullable: boolean;
}
type TreeState = { status: 'loading' } | { status: 'ok'; schemas: TreeSchema[] } | { status: 'error'; error: string };
type ColumnState = { status: 'loading' } | { status: 'ok'; columns: TreeColumn[] } | { status: 'error'; error: string };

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
    <div className="relative flex-1 min-w-0">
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
        className="w-full bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono truncate"
      />
      {open && (
        <div
          ref={listRef}
          className="absolute z-30 left-0 right-0 mt-1 max-h-60 overflow-y-auto bg-jb-panel border border-jb-border rounded shadow-2xl"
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
                <span
                  className="ml-2 shrink-0 text-[10px] font-bold px-1.5 rounded"
                  style={{ backgroundColor: `${c.environment.primary_color}22`, color: c.environment.primary_color }}
                >
                  {envLabel(c)}
                </span>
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
  onAddConnection,
  onEditConnection,
  reloadToken,
  onOpenCacheManager,
  groups,
  connState = 'none',
  onDisconnect,
}) => {
  const { t } = useI18n();
  const [trees, setTrees] = useState<Record<string, TreeState>>({});
  const [columns, setColumns] = useState<Record<string, ColumnState>>({});
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  /** 오브젝트 트리 검색어 (이름 부분 일치, 대소문자 무시) */
  const [filter, setFilter] = useState('');
  const q = filter.trim().toLowerCase();
  const hit = (name: string) => !q || name.toLowerCase().includes(q);
  const [refreshing, setRefreshing] = useState(false);
  const lastToken = useRef(reloadToken);
  /** 트리 노드 우클릭 메뉴 */
  const [treeMenu, setTreeMenu] = useState<ContextMenuState | null>(null);

  const conn = currentConnection;
  const key = conn ? cacheKeyOf(conn) : null;
  const tree = key ? trees[key] : undefined;

  const post = async <T,>(path: string, body: unknown): Promise<T> => {
    const res = await fetch(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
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
      });
      setTrees((prev) => ({
        ...prev,
        [k]: data.error ? { status: 'error', error: data.error } : { status: 'ok', schemas: data.schemas },
      }));
    } catch (err) {
      setTrees((prev) => ({ ...prev, [k]: { status: 'error', error: String(err) } }));
    }
  };

  // 선택된 접속이 바뀌면(또는 접속 정보가 수정되면) 해당 접속의 트리를 불러온다. 이미 불러온 접속은 캐시를 재사용.
  // 스키마 캐시가 바뀌면(reloadToken) 서버 캐시에서 다시 읽는다.
  useEffect(() => {
    if (!conn) return;
    if (!trees[cacheKeyOf(conn)]) loadTree(conn);
    else if (reloadToken !== lastToken.current) loadTree(conn, true);
    lastToken.current = reloadToken;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, reloadToken]);

  // 새로고침: 대상 스키마를 DB 에서 다시 읽어 캐시를 갱신한 뒤 트리를 갱신
  const refresh = async () => {
    if (!conn || !key) return;
    setRefreshing(true);
    try {
      await post('/api/cache/refresh', { kind: dbKindFromUrl(conn.connection_url), connection_url: conn.connection_url });
      setColumns((prev) => Object.fromEntries(Object.entries(prev).filter(([k]) => !k.startsWith(`${key}|`))));
      await loadTree(conn, true);
    } catch (err) {
      setTrees((prev) => ({ ...prev, [key]: { status: 'error', error: String(err) } }));
    } finally {
      setRefreshing(false);
    }
  };

  // 접속(루트) 노드만 기본 펼침, 스키마/폴더/오브젝트는 기본 접힘
  const rootId = key ? `${key}|root` : 'root';
  const defaultOpen = (nodeId: string) => nodeId === rootId;
  const toggle = (nodeId: string) => setExpanded((prev) => ({ ...prev, [nodeId]: !(prev[nodeId] ?? defaultOpen(nodeId)) }));

  // 테이블을 펼칠 때 컬럼을 지연 조회
  const toggleTable = (tbl: TreeTable) => {
    if (!conn || !key) return;
    const nodeId = `${key}|tbl|${tbl.schema}|${tbl.name}`;
    const colKey = `${key}|col|${tbl.schema}|${tbl.name}`;
    toggle(nodeId);
    if (columns[colKey]) return;

    setColumns((prev) => ({ ...prev, [colKey]: { status: 'loading' } }));
    post<{ columns: TreeColumn[]; error: string | null }>('/api/schema/columns', {
      kind: dbKindFromUrl(conn.connection_url),
      connection_url: conn.connection_url,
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

  /* ---- 우클릭 메뉴 */
  const copyText = (s: string) => navigator.clipboard?.writeText(s);
  const refreshItem = (): MenuItem => ({ label: t('sidebar.refresh'), icon: RefreshCw, disabled: !conn || refreshing, onSelect: refresh });
  const openMenu = (e: React.MouseEvent, title: string, items: MenuItem[]) => {
    e.preventDefault();
    e.stopPropagation();
    setTreeMenu({ x: e.clientX, y: e.clientY, title, items });
  };
  const copyNameItems = (schema: string, name: string): MenuItem[] => [
    { label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(name) },
    { label: t('ctx.copyQualifiedName'), onSelect: () => copyText(`${schema}.${name}`) },
  ];
  const tableMenu = (e: React.MouseEvent, tbl: TreeTable) =>
    openMenu(e, `${tbl.is_view ? 'VIEW' : 'TABLE'} ${tbl.schema}.${tbl.name}`, [
      { label: t('ctx.quickQuery'), icon: Play, shortcut: t('ctx.doubleClick'), onSelect: () => onTableDoubleClick(tbl.name) },
      'separator',
      ...copyNameItems(tbl.schema, tbl.name),
      'separator',
      refreshItem(),
    ]);
  const routineMenu = (e: React.MouseEvent, r: TreeRoutine) =>
    openMenu(e, `${r.is_function ? 'FUNCTION' : 'PROCEDURE'} ${r.schema}.${r.name}`, [
      {
        label: t('ctx.openDefinition'),
        icon: FileCode,
        shortcut: t('ctx.doubleClick'),
        onSelect: () => onRoutineOpen({ schema: r.schema, name: r.name, is_function: r.is_function }),
      },
      'separator',
      ...copyNameItems(r.schema, r.name),
      'separator',
      refreshItem(),
    ]);
  const plainMenu = (e: React.MouseEvent, title: string, name?: string) =>
    openMenu(e, title, [...(name ? [{ label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(name) }, 'separator' as const] : []), refreshItem()]);
  // 커넥션 끊기: 열린 연결이 있을 때만
  const canDisconnect = !!conn && !!onDisconnect && connState === 'connected';
  const disconnect = () => {
    if (conn && onDisconnect) onDisconnect(conn);
  };
  const disconnectItem = (): MenuItem => ({ label: t('conn.disconnect'), icon: Unplug, disabled: !canDisconnect, onSelect: disconnect });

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
        <span className="bg-amber-400/30 text-amber-200 rounded-sm">{name.slice(i, i + q.length)}</span>
        {name.slice(i + q.length)}
      </>
    );
  };

  const renderTable = (tbl: TreeTable) => {
    if (!key) return null;
    const nodeId = `${key}|tbl|${tbl.schema}|${tbl.name}`;
    const colState = columns[`${key}|col|${tbl.schema}|${tbl.name}`];
    const open = !!expanded[nodeId];
    return (
      <div key={`${tbl.schema}.${tbl.name}`}>
        <div
          onClick={() => toggleTable(tbl)}
          onDoubleClick={() => onTableDoubleClick(tbl.name)}
          onContextMenu={(e) => tableMenu(e, tbl)}
          className="flex items-center justify-between px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer group"
        >
          <div className="flex items-center space-x-1.5 min-w-0">
            {open ? <ChevronDown className="w-3 h-3 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3 h-3 shrink-0 text-jb-muted" />}
            {tbl.is_view ? <Eye className="w-3.5 h-3.5 shrink-0 text-purple-400" /> : <Table2 className="w-3.5 h-3.5 shrink-0 text-cyan-400" />}
            <span className="font-semibold text-jb-text group-hover:text-jb-accent truncate">{mark(tbl.name)}</span>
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
              <div className="px-1 text-[10px] text-red-400 break-words">{colState.error}</div>
            ) : (
              colState.columns.map((col) => (
                <div
                  key={col.name}
                  onContextMenu={(e) =>
                    openMenu(e, `COLUMN ${tbl.name}.${col.name}`, [
                      { label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(col.name) },
                      { label: t('ctx.copyQualifiedName'), onSelect: () => copyText(`${tbl.name}.${col.name}`) },
                    ])
                  }
                  className="flex items-center justify-between px-1 py-0.5 hover:bg-jb-hover rounded text-[10px]"
                >
                  <div className="flex items-center space-x-1 min-w-0 text-jb-text">
                    {col.is_pk ? (
                      <Key className="w-3 h-3 text-amber-400 shrink-0" />
                    ) : (
                      <span className="w-3 shrink-0 text-center text-jb-muted">·</span>
                    )}
                    <span className={col.is_pk ? 'text-amber-300 font-semibold truncate' : 'truncate'}>{col.name}</span>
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

  const renderFolder = (folderId: string, label: string, icon: string, all: TreeTable[]) => {
    const tables = all.filter((x) => hit(x.name));
    if (tables.length === 0) return null;
    return (
      <div>
        <div
          onClick={() => toggle(folderId)}
          onContextMenu={(e) => plainMenu(e, label)}
          className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
        >
          {isOpen(folderId, true) ? <ChevronDown className="w-3 h-3 shrink-0" /> : <ChevronRight className="w-3 h-3 shrink-0" />}
          <Folder className={`w-3.5 h-3.5 shrink-0 ${icon}`} />
          <span className="truncate">
            {label} ({tables.length})
          </span>
        </div>
        {isOpen(folderId, true) && <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">{tables.map(renderTable)}</div>}
      </div>
    );
  };

  const renderRoutines = (folderId: string, all: TreeRoutine[]) => {
    const routines = all.filter((r) => hit(r.name));
    if (routines.length === 0) return null;
    return (
      <div>
        <div
          onClick={() => toggle(folderId)}
          onContextMenu={(e) => plainMenu(e, t('tree.routines'))}
          className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
        >
          {isOpen(folderId, true) ? <ChevronDown className="w-3 h-3 shrink-0" /> : <ChevronRight className="w-3 h-3 shrink-0" />}
          <Folder className="w-3.5 h-3.5 shrink-0 text-orange-400/80" />
          <span className="truncate">
            {t('tree.routines')} ({routines.length})
          </span>
        </div>
        {isOpen(folderId, true) && (
          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
            {routines.map((r) => {
              // 펼침: 파라미터 목록 (캐시에 함께 적재되어 있어 DB 왕복 없음). 더블클릭: 정의를 새 탭에
              const nodeId = `${folderId}|${r.schema}|${r.name}`;
              const open = !!expanded[nodeId];
              const params = r.params ?? [];
              const args = params.filter((p) => p.mode !== 'RETURN');
              const ret = params.find((p) => p.mode === 'RETURN');
              return (
                <div key={`${r.schema}.${r.name}`}>
                  <div
                    onClick={() => toggle(nodeId)}
                    onDoubleClick={() => onRoutineOpen({ schema: r.schema, name: r.name, is_function: r.is_function })}
                    onContextMenu={(e) => routineMenu(e, r)}
                    title={`${r.is_function ? 'FUNCTION' : 'PROCEDURE'} ${r.schema}.${r.name}${r.valid ? '' : ` (${t('tree.invalid')})`}\n${t('tree.routineOpenHint')}`}
                    className="flex items-center justify-between px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer group"
                  >
                    <div className="flex items-center space-x-1.5 min-w-0">
                      {open ? <ChevronDown className="w-3 h-3 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3 h-3 shrink-0 text-jb-muted" />}
                      {r.is_function ? (
                        <SquareFunction className="w-3.5 h-3.5 text-orange-400 shrink-0" />
                      ) : (
                        <Workflow className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                      )}
                      <span className={`font-semibold truncate group-hover:text-jb-accent ${r.valid ? 'text-jb-text' : 'text-red-400 line-through'}`}>{mark(r.name)}</span>
                      {!r.valid && <AlertCircle className="w-3 h-3 text-red-400 shrink-0" />}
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

  const renderSynonyms = (folderId: string, all: TreeSynonym[]) => {
    // 시노님은 이름 또는 대상(OWNER.NAME)으로 찾는다
    const synonyms = all.filter((s) => hit(s.name) || hit(`${s.target_owner}.${s.target_name}`));
    if (synonyms.length === 0) return null;
    return (
      <div>
        <div
          onClick={() => toggle(folderId)}
          onContextMenu={(e) => plainMenu(e, t('tree.synonyms'))}
          className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
        >
          {isOpen(folderId, true) ? <ChevronDown className="w-3 h-3 shrink-0" /> : <ChevronRight className="w-3 h-3 shrink-0" />}
          <Folder className="w-3.5 h-3.5 shrink-0 text-teal-400/80" />
          <span className="truncate">
            {t('tree.synonyms')} ({synonyms.length})
          </span>
        </div>
        {isOpen(folderId, true) && (
          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
            {synonyms.map((s) => (
              <div
                key={`${s.owner}.${s.name}`}
                onContextMenu={(e) =>
                  openMenu(e, `SYNONYM ${s.owner}.${s.name}`, [
                    ...copyNameItems(s.owner, s.name),
                    { label: t('ctx.copyTarget'), onSelect: () => copyText(`${s.target_owner}.${s.target_name}`) },
                    'separator',
                    refreshItem(),
                  ])
                }
                title={`${s.owner === 'PUBLIC' ? 'PUBLIC SYNONYM' : 'SYNONYM'} ${s.owner}.${s.name} → ${s.target_owner}.${s.target_name}`}
                className="flex items-center justify-between pl-[18px] pr-1.5 py-0.5 hover:bg-jb-hover rounded cursor-default"
              >
                <div className="flex items-center space-x-1.5 min-w-0">
                  <Link2 className="w-3.5 h-3.5 text-teal-400 shrink-0" />
                  <span className="font-semibold text-jb-text truncate">{mark(s.name)}</span>
                  {s.owner === 'PUBLIC' && <span className="text-[9px] text-jb-muted">PUBLIC</span>}
                </div>
                <span className="text-[9px] text-jb-muted ml-2 truncate max-w-[45%] shrink-0">
                  {s.target_owner}.{s.target_name}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
    );
  };

  // 검색 결과: 스키마별 일치 개수 (0 이면 그 스키마는 숨김)
  const matchCount = (sch: TreeSchema) =>
    sch.tables.filter((x) => hit(x.name)).length +
    (sch.routines ?? []).filter((r) => hit(r.name)).length +
    (sch.synonyms ?? []).filter((s) => hit(s.name) || hit(`${s.target_owner}.${s.target_name}`)).length;
  const totalMatches = q && tree?.status === 'ok' ? tree.schemas.reduce((n, sch) => n + matchCount(sch), 0) : 0;

  return (
    <aside className="w-full bg-jb-panel border-r border-jb-border flex flex-col h-full select-none text-xs">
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

      {/* 접속 선택: 입력으로 검색 */}
      <div className="p-2 border-b border-jb-border bg-jb-panel">
        <label className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider block mb-1">
          {t('sidebar.activeDataSource')}
        </label>
        <div className="flex items-center space-x-1">
          <ConnectionCombobox connections={connections} groups={groups} current={conn} onSelect={onSelectConnection} />
          <button
            title={t('sidebar.editDataSource')}
            disabled={!conn}
            onClick={() => conn && onEditConnection(conn)}
            className="p-1.5 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40"
          >
            <Pencil className="w-3.5 h-3.5" />
          </button>
          {onDisconnect && (
            <button
              title={`${t('conn.disconnect')} — ${t('conn.disconnectTitle')}`}
              aria-label={t('conn.disconnect')}
              disabled={!canDisconnect}
              onClick={disconnect}
              className="p-1.5 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40"
            >
              <Unplug className="w-3.5 h-3.5" />
            </button>
          )}
        </div>

        {conn && (
          <div className="mt-1.5 flex items-center justify-between text-[11px] text-jb-muted">
            <span className="flex items-center space-x-1.5 truncate">
              <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: conn.environment.primary_color }} />
              <span className="truncate">{conn.connection_url}</span>
            </span>
            <span
              className="text-[10px] font-bold px-1.5 py-0.2 rounded"
              style={{ backgroundColor: `${conn.environment.primary_color}22`, color: conn.environment.primary_color }}
            >
              {envLabel(conn)}
            </span>
          </div>
        )}
      </div>

      {/* 오브젝트 트리 검색 (이름 부분 일치) */}
      {conn && (
        <div className="px-2 py-1.5 border-b border-jb-border bg-jb-panel">
          <div className="relative flex items-center">
            <Search className="absolute left-1.5 w-3.5 h-3.5 shrink-0 text-jb-muted pointer-events-none" />
            <input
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
          {q && tree?.status === 'ok' && (
            <div className="mt-1 text-[10px] text-jb-muted">
              {totalMatches > 0 ? t('tree.searchMatches', { n: totalMatches }) : t('tree.searchNone')}
            </div>
          )}
        </div>
      )}

      {/* 데이터베이스 객체 트리: 선택된 접속과 동기화 */}
      <div className="flex-1 overflow-y-auto p-1.5 space-y-0.5 font-mono text-[11px] text-jb-text">
        {conn && (
          <div>
            <div
              onClick={() => toggle(rootId)}
              onContextMenu={(e) =>
                onDisconnect
                  ? openMenu(e, conn.name, [
                      { label: t('ctx.copyName'), icon: Copy, onSelect: () => copyText(conn.name) },
                      'separator',
                      refreshItem(),
                      disconnectItem(),
                    ])
                  : plainMenu(e, conn.name, conn.name)
              }
              className="flex items-center space-x-1 px-1.5 py-1 hover:bg-jb-hover rounded cursor-pointer text-jb-text font-semibold"
            >
              {isOpen(rootId, true) ? <ChevronDown className="w-3.5 h-3.5 shrink-0 text-jb-muted" /> : <ChevronRight className="w-3.5 h-3.5 shrink-0 text-jb-muted" />}
              <Server className="w-3.5 h-3.5 shrink-0" style={{ color: conn.environment.primary_color }} />
              <span className="truncate">{conn.name}</span>
              {connState === 'connected' ? (
                <Plug className="w-3 h-3 shrink-0 text-jb-success" aria-label={t('conn.state.connected')} />
              ) : connState === 'disconnected' ? (
                <Unplug className="w-3 h-3 shrink-0 text-jb-muted" aria-label={t('conn.state.disconnected')} />
              ) : null}
            </div>

            {isOpen(rootId, true) && (
              <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                {!tree || tree.status === 'loading' ? (
                  <div className="flex items-center space-x-1.5 px-1.5 py-1 text-jb-muted">
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    <span>{t('tree.loading')}</span>
                  </div>
                ) : tree.status === 'error' ? (
                  <div className="px-1.5 py-1 space-y-1">
                    <div className="flex items-start space-x-1.5 text-red-400">
                      <AlertCircle className="w-3.5 h-3.5 shrink-0 mt-0.5" />
                      <span className="break-words">{t('tree.error', { error: tree.error })}</span>
                    </div>
                    <button onClick={refresh} className="px-2 py-0.5 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover">
                      {t('tree.retry')}
                    </button>
                  </div>
                ) : tree.schemas.every((s) => s.tables.length === 0 && !s.routines?.length && !s.synonyms?.length) ? (
                  <div className="px-1.5 py-1 text-jb-muted">{t('tree.empty')}</div>
                ) : (
                  tree.schemas.map((sch) => {
                    const schemaId = `${key}|sch|${sch.name}`;
                    if (q && matchCount(sch) === 0) return null;
                    return (
                      <div key={sch.name}>
                        <div
                          onClick={() => toggle(schemaId)}
                          onContextMenu={(e) => plainMenu(e, `SCHEMA ${sch.name}`, sch.name)}
                          className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
                        >
                          {isOpen(schemaId, true) ? <ChevronDown className="w-3 h-3 shrink-0" /> : <ChevronRight className="w-3 h-3 shrink-0" />}
                          <Folder className="w-3.5 h-3.5 shrink-0 text-amber-500/80" />
                          <span
                            className="font-medium text-jb-text truncate"
                            title={sch.loaded_at_ms ? t('tree.cachedAt', { time: new Date(sch.loaded_at_ms).toLocaleString() }) : undefined}
                          >
                            {sch.name}
                          </span>
                          {sch.error && <AlertCircle className="w-3 h-3 text-red-400 shrink-0" />}
                        </div>
                        {isOpen(schemaId) && sch.error && (
                          <div className="ml-6 mt-0.5 text-[10px] text-red-400 break-words">{sch.error}</div>
                        )}
                        {isOpen(schemaId) && !sch.error && sch.tables.length === 0 && !sch.routines?.length && !sch.synonyms?.length && (
                          <div className="ml-6 mt-0.5 text-[10px] text-jb-muted">{t('tree.noObjects')}</div>
                        )}
                        {isOpen(schemaId, true) && (
                          <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                            {renderFolder(`${schemaId}|tables`, t('tree.tables'), 'text-blue-400/80', sch.tables.filter((x) => !x.is_view))}
                            {renderFolder(`${schemaId}|views`, t('tree.views'), 'text-purple-400/80', sch.tables.filter((x) => x.is_view))}
                            {renderRoutines(`${schemaId}|routines`, sch.routines ?? [])}
                            {renderSynonyms(`${schemaId}|synonyms`, sch.synonyms ?? [])}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            )}
          </div>
        )}
      </div>

      {treeMenu && <ContextMenu {...treeMenu} onClose={() => setTreeMenu(null)} />}
    </aside>
  );
};
