import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Table2,
  Terminal,
  Check,
  RotateCcw,
  Plus,
  Trash2,
  CopyPlus,
  Filter,
  Download,
  Layers,
  AlertCircle,
  ListEnd,
  Rows3,
  PanelTop,
  GitCompareArrows,
  History,
  SquareTerminal,
  ListTree,
  X,
  Ban,
  AlertTriangle
} from 'lucide-react';
import { ConnectionProfile, DatabaseKind, QueryResult, DataValue, ConsoleEntry, RecordField, MultiDbRun, MultiView, dbTimeOf } from '../types';
import { ResultGrid, Cell as GridCell } from './ResultGrid';
import { HistoryPanel } from './HistoryPanel';
import { useI18n } from '../i18n';
import { useMessage } from './MessageDialog';
import { ExportFormat, ExportTable, saveExport, saveTextFile } from '../utils/exportResult';
import { DmlKind, DmlTarget, dmlUnavailable, generateDml, keyColumnsOf } from '../utils/sqlGenerate';
import { mergeMultiRun } from '../utils/multiMerge';
import { DEFAULT_DIFF_OPTIONS, MultiDiffOptions } from '../utils/multiDiff';
import { dbKindFromUrl } from '../utils/dbKind';
import { isDml } from '../utils/sqlStatements';
import { FitRow } from './FitRow';
import { TerminalPanel } from './TerminalPanel';
import { MultiDiffView } from './MultiDiffView';
import { PlanTreeView } from './PlanTreeView';
import { buildPlanTree } from '../utils/planTree';
import type { CancelReport } from '../utils/cancelReport';
import type { ShellInfo } from '../terminal/terminalStore';
import { localizeServerNote } from '../utils/serverNotes';

// 멀티 DB 결과 그리드는 읽기 전용: 편집 관련 props 는 고정 값 (memo 가 깨지지 않도록 모듈 상수)
const NO_DIRTY: Record<string, { original: DataValue; current: DataValue }> = {};
const NO_NEW_ROWS: DataValue[][] = [];
const NO_DELETED = new Set<number>();
const NO_KEYS: string[] = [];
const noop = () => undefined;
const NO_CONNECTIONS: ConnectionProfile[] = [];
const NO_SHELLS: ShellInfo[] = [];

// 좁을 때 줄이는 순서 (FitRow). 덜 중요한 것이 먼저다
/** 탭 줄: DB 시간 → 전체 시간 → 결과 탭의 테이블 이름 → 탭 글자(아이콘만) → 결과 탭의 행 수 → Rows 글자(숫자만) → 가로 스크롤 */
const HEAD_STEPS = ['db', 'time', 'names', 'labels', 'counts', 'rows', 'scroll'] as const;
/** 도구 줄: 필터 칸 너비 → 멀티 실행 정보와 SQL → 보기 버튼 글자(아이콘만) → 두 줄로 */
const TOOL_STEPS = ['filter', 'info', 'labels', 'wrap'] as const;

interface BottomPanelProps {
  data: QueryResult | null;
  onCellChange: (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => void;
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  onSelectCell: (colName: string, value: DataValue, record: RecordField[], refresh?: boolean) => void;
  /** 결과 그리드 선택 위치를 탭별로 보관 (stateKey = 콘솔 탭 ID) */
  gridStateKey?: string;
  gridActive?: GridCell | null;
  onGridActiveChange?: (cell: GridCell | null) => void;
  onApplyClick: () => void;
  tableName?: string;
  /** 결과 테이블의 스키마 (SQL 문 생성). 모르면 null */
  tableSchema?: string | null;
  consoleLog: ConsoleEntry[];
  onClearConsole: () => void;
  /** 단일 테이블 SELECT 결과라서 행 추가/삭제/적용이 가능한지 */
  editable: boolean;
  hasMore: boolean;
  fetching: boolean;
  fetchSize: number;
  onFetchMore: () => void;
  onFetchAll: () => void;
  primaryKeys: string[];
  /** 편집 불가 사유 (편집 가능하면 null) */
  notice: string | null;
  /** 적용 대기 중인 변경 수 (셀 수정 + 추가 + 삭제) */
  pendingCount: number;
  newRows: DataValue[][];
  deletedRows: Set<number>;
  onNewRowChange: (newRowIndex: number, colIndex: number, value: DataValue) => void;
  onAddRow: () => void;
  /** 붙여넣기로 넘친 줄을 새 행으로 추가 */
  onAddRows?: (rows: DataValue[][]) => void;
  /** 선택 행들(셀 영역에 걸친 행 포함)을 삭제 표시 */
  onDeleteRow: (rows: number[]) => void;
  onRevert: () => void;
  /** 실행 기록 탭: 접속 이름 표시, 에디터에 넣기, 현재 접속에서 다시 실행 */
  connections?: ConnectionProfile[];
  currentConnectionId?: string | null;
  onInsertSql?: (sql: string) => void;
  onRunSql?: (sql: string) => void;
  canRunSql?: boolean;
  /** 그리드 변경 되돌리기: 변경 직전 기록 / 되돌리기 / 다시 실행 */
  onBeforeGridEdit?: () => void;
  onUndo?: () => void;
  onRedo?: () => void;
  canUndo?: boolean;
  canRedo?: boolean;
  /** 현재 선택된 접속 이름 (콘솔 표시용, 없으면 null) */
  connectionName: string | null;
  /** 현재 접속의 DB 종류 (그리드의 IN 조건 값 복사 형식) */
  dbKind?: DatabaseKind;
  /** 멀티 DB 실행 결과 (있으면 결과 탭이 생긴다) */
  multiRun: MultiDbRun | null;
  /** 멀티 DB 결과 보기: 한 그리드(merged) / DB 별 탭(split) / 기준 DB 와의 차이(diff) */
  multiView?: MultiView;
  onMultiViewChange?: (view: MultiView) => void;
  /** 차이 보기 설정 */
  multiDiff?: MultiDiffOptions;
  onMultiDiffChange?: (patch: Partial<MultiDiffOptions>) => void;
  /** 실행으로 새 조회 결과를 받을 때마다 바뀌는 값. 바뀌면 결과 그리드 탭으로 전환한다 */
  resultSeq?: number;
  /** 탭의 결과 그리드 목록 (번호 순, 보고 있는 결과 포함). 없으면 결과 탭 하나 */
  results?: ResultTabInfo[];
  /** 보고 있는 결과 그리드 ID */
  activeResultId?: string;
  onSelectResult?: (id: string) => void;
  onCloseResult?: (id: string) => void;
  /** 실행·더 불러오기·적용 중: 결과 그리드를 바꾸거나 닫지 않는다 */
  resultLocked?: boolean;
  /** 마지막 실행을 취소했으면 어떻게 끝났는지 (결과 위에 표시) */
  cancelReport?: CancelReport | null;
  onDismissCancelReport?: () => void;
  /** 통합 터미널을 쓸 수 있는지 (원격 허용 모드 서버면 false: 터미널 탭을 숨긴다) */
  terminalEnabled?: boolean;
  /** 서버의 셸 목록 */
  shells?: ShellInfo[];
  /** 새 터미널의 셸 ID (설정의 기본 셸, 없으면 서버 기본 셸) */
  defaultShellId?: string | null;
  /** 새 터미널을 연다 (shellId 가 없으면 기본 셸) */
  onNewTerminal?: (shellId?: string) => void;
  /** 새 터미널 단축키 (툴팁) */
  newTerminalKey?: string;
  /** 새 터미널을 열 때마다 바뀌는 값. 바뀌면 터미널 탭으로 전환한다 */
  terminalSeq?: number;
  /** 열려 있는 터미널 수 (터미널 탭을 처음 누를 때 없으면 새로 연다) */
  terminalCount?: number;
}

/** 결과 그리드 탭 하나 (Result N): 테이블 이름, 받은 행 수(결과가 없으면 null), 더 불러올 행이 있는지, 적용하지 않은 변경이 있는지 */
export interface ResultTabInfo {
  id: string;
  no: number;
  table: string;
  rows: number | null;
  more: boolean;
  dirty: boolean;
}

// props 가 바뀌지 않으면 다시 그리지 않는다 (에디터 입력, 우측 패널 갱신 등 App 리렌더와 분리).
// 상위는 콜백/배열을 고정 참조로 넘겨야 효과가 있다.
export const BottomPanel = React.memo(function BottomPanel({
  data,
  onCellChange,
  dirtyCells,
  onSelectCell,
  gridStateKey,
  gridActive,
  onGridActiveChange,
  onApplyClick,
  tableName = 'users',
  tableSchema = null,
  consoleLog,
  onClearConsole,
  editable,
  hasMore,
  fetching,
  fetchSize,
  onFetchMore,
  onFetchAll,
  primaryKeys,
  notice,
  pendingCount,
  newRows,
  deletedRows,
  onNewRowChange,
  onAddRow,
  onAddRows,
  onDeleteRow,
  onRevert,
  onBeforeGridEdit,
  connections = NO_CONNECTIONS,
  currentConnectionId = null,
  onInsertSql = noop,
  onRunSql = noop,
  canRunSql = false,
  onUndo,
  onRedo,
  canUndo = false,
  canRedo = false,
  connectionName,
  dbKind,
  multiRun,
  multiView = 'merged',
  onMultiViewChange = noop,
  multiDiff = DEFAULT_DIFF_OPTIONS,
  onMultiDiffChange = noop,
  resultSeq = 0,
  results,
  activeResultId,
  onSelectResult = noop,
  onCloseResult = noop,
  resultLocked = false,
  cancelReport = null,
  onDismissCancelReport = noop,
  terminalEnabled = false,
  shells = NO_SHELLS,
  defaultShellId = null,
  onNewTerminal = noop,
  newTerminalKey = '',
  terminalSeq = 0,
  terminalCount = 0,
}: BottomPanelProps) {
  const { t } = useI18n();
  const message = useMessage();
  const [activeTab, setActiveTab] = useState<'result' | 'console' | 'multi' | 'history' | 'terminal'>('result');
  // 보고 있는 결과 그리드 탭이 보이게 스크롤 (새 결과 그리드를 열거나 전환했을 때)
  const resultTabsRef = useRef<HTMLDivElement>(null);
  const showActiveResultTab = () =>
    resultTabsRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  useEffect(() => {
    showActiveResultTab();
  }, [activeResultId, results, activeTab]);
  // 창이나 사이드바 크기가 바뀌어 탭 자리가 좁아져도 보이게 한다
  useEffect(() => {
    if (!resultTabsRef.current) return;
    const ro = new ResizeObserver(showActiveResultTab);
    ro.observe(resultTabsRef.current);
    return () => ro.disconnect();
  }, []);
  const [filterText, setFilterText] = useState<string>('');
  // 실행 계획(Explain) 결과: 정제한 트리로도 본다 (알아보지 못한 출력이면 null: 원본 그리드만)
  const planTree = useMemo(() => (data?.explain ? buildPlanTree(data, dbKind) : null), [data, dbKind]);
  // 계획 보기 방식: 플랜 트리 / 원본 출력 (실행이 바뀌어도 마지막 선택을 유지)
  const [planView, setPlanView] = useState<'tree' | 'raw'>('tree');

  const dirtyCount = pendingCount;
  // 선택 행들 (셀 영역이면 걸친 행 모두, 아니면 선택 셀의 행)
  const [selectedRows, setSelectedRows] = useState<number[]>([]);
  // 결과 그리드가 채우는 행 복제 함수 (툴바 버튼)
  const duplicateRef = useRef<(() => void) | null>(null);

  // ---- 멀티 DB 결과: 새 실행 결과가 오면 그 탭의 첫 DB 를 보여 준다
  const [multiIdx, setMultiIdx] = useState(0);
  const [multiSeq, setMultiSeq] = useState(0); // 실행마다 그리드 상태(정렬/스크롤)를 새로 시작하기 위한 key
  useEffect(() => {
    // 멀티 결과가 없는 탭으로 오면 결과 탭으로 돌아간다
    if (!multiRun) {
      setActiveTab((v) => (v === 'multi' ? 'result' : v));
      return;
    }
    setActiveTab('multi');
    setMultiIdx(0);
    setMultiSeq((n) => n + 1);
  }, [multiRun]);
  // ---- 새 조회 결과를 받으면 (콘솔을 보고 있었어도) 결과 그리드 탭으로 전환
  const lastResultSeq = useRef(resultSeq);
  useEffect(() => {
    if (resultSeq === lastResultSeq.current) return;
    lastResultSeq.current = resultSeq;
    setActiveTab('result');
  }, [resultSeq]);

  // ---- 새 터미널을 열면 터미널 탭으로 전환
  const lastTerminalSeq = useRef(terminalSeq);
  useEffect(() => {
    if (terminalSeq === lastTerminalSeq.current) return;
    lastTerminalSeq.current = terminalSeq;
    setActiveTab('terminal');
  }, [terminalSeq]);
  // 터미널을 쓸 수 없게 되면 (서버 응답) 결과 탭으로
  useEffect(() => {
    if (!terminalEnabled) setActiveTab((v) => (v === 'terminal' ? 'result' : v));
  }, [terminalEnabled]);

  // ---- 콘솔 출력: 기본은 마지막 행을 따라간다 (툴바 버튼으로 켜고 끈다)
  const [followTail, setFollowTail] = useState(true);
  const consoleRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (activeTab !== 'console' || !followTail) return;
    const el = consoleRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [activeTab, followTail, consoleLog, dirtyCount]);

  const multiSel = multiRun?.results[multiIdx] ?? null;
  const multiOk = multiRun?.results.filter((r) => r.success).length ?? 0;
  const merged = multiView === 'merged';
  const connColumn = t('bottom.multiConnColumn');
  const mergedData = useMemo(() => (multiRun && merged ? mergeMultiRun(multiRun, connColumn) : null), [multiRun, merged, connColumn]);
  // 멀티 DB 결과의 DB 종류 (값 복사·SQL 문 생성의 리터럴 형식). 합친 결과는 모든 대상이 같은 종류일 때만
  const kindOfConn = (id: string | undefined): DatabaseKind => {
    const c = id ? connections.find((x) => x.id === id) : undefined;
    return c ? dbKindFromUrl(c.connection_url) : 'custom';
  };
  const mergedKind: DatabaseKind = (() => {
    const kinds = [...new Set((multiRun?.results ?? []).map((r) => kindOfConn(r.connectionId)))];
    return kinds.length === 1 ? kinds[0] : 'custom';
  })();
  const multiFailed = multiRun?.results.filter((r) => !r.success) ?? [];

  const terminalLabel = terminalCount > 0 ? t('bottom.terminalN', { n: terminalCount }) : t('bottom.terminal');
  const multiInfo = multiRun ? t('bottom.multiInfo', { time: multiRun.time, ok: multiOk, fail: multiRun.results.length - multiOk }) : '';

  // 헤더 통계/내보내기에 쓰는 "지금 보이는 결과"
  const shownData =
    activeTab === 'multi' ? (merged ? mergedData : multiView === 'diff' ? null : multiSel?.data ?? null) : activeTab === 'result' ? data : null;
  const shownHasMore = activeTab === 'result' && hasMore;
  const rowsText = shownData ? `${shownData.total_rows}${shownHasMore ? '+' : ''}` : '';
  const timeTitle = shownData
    ? t('bottom.timeTitle', { total: shownData.execution_time_ms, db: dbTimeOf(shownData), connect: shownData.connect_time_ms ?? 0 })
    : '';

  // ---- 내보내기 (현재 보이는 그리드가 등록한 함수로 데이터를 받는다)
  const exportRef = useRef<(() => ExportTable) | null>(null);
  const [exportMenu, setExportMenu] = useState(false);
  const exportMenuRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!exportMenu) return;
    const onDown = (e: MouseEvent) => {
      if (exportMenuRef.current && !exportMenuRef.current.contains(e.target as Node)) setExportMenu(false);
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [exportMenu]);

  // SQL 문 내보내기 대상: 결과 탭은 현재 접속·테이블·키, 멀티 DB 결과는 테이블/키를 모르므로 INSERT 만 (자리표시 테이블)
  const sqlTargetOf = (cols: { name: string; rawType?: string; is_primary_key?: boolean }[]): DmlTarget => {
    const single = activeTab === 'result';
    return {
      kind: single ? dbKind ?? 'custom' : merged ? mergedKind : kindOfConn(multiSel?.connectionId),
      table: single ? tableName || null : null,
      schema: single ? tableSchema : null,
      columns: cols,
      keyCols: single ? keyColumnsOf(cols, primaryKeys) : [],
    };
  };
  const shownSqlTarget = shownData
    ? sqlTargetOf(shownData.columns.map((c) => ({ name: c.name, rawType: c.raw_type_name, is_primary_key: c.is_primary_key })))
    : null;
  const allCols = shownData ? shownData.columns.map((_c, i) => i) : [];

  const doExportSql = async (dml: DmlKind) => {
    setExportMenu(false);
    const getTable = exportRef.current;
    if (!getTable || !shownData) return;
    if (shownHasMore && !(await message.confirm({ message: t('export.partial', { n: shownData.rows.length }) }))) return;
    const table = getTable();
    const target = sqlTargetOf(
      table.columns.map((name, i) => ({ name, rawType: table.types?.[i], is_primary_key: table.keys?.[i] })),
    );
    const sql = generateDml(dml, target, table.rows, table.columns.map((_c, i) => i));
    if (!sql) return;
    const name = `${activeTab === 'multi' ? multiSel?.connectionName ?? 'result' : tableName || 'result'}-${dml}`;
    try {
      const path = await saveTextFile(name, 'sql', sql + '\n');
      if (path) message.success(t('export.saved', { n: table.rows.length, path }));
    } catch (err) {
      message.error(t('export.failed'), localizeServerNote(err instanceof Error ? err.message : String(err), t));
    }
  };

  const doExport = async (format: ExportFormat) => {
    setExportMenu(false);
    const getTable = exportRef.current;
    if (!getTable || !shownData) return;
    if (shownHasMore && !(await message.confirm({ message: t('export.partial', { n: shownData.rows.length }) }))) return;
    const table = getTable();
    const name = activeTab === 'multi' ? multiSel?.connectionName ?? 'result' : tableName || 'result';
    try {
      const path = await saveExport(name, format, table);
      if (path) message.success(t('export.saved', { n: table.rows.length, path }));
    } catch (err) {
      message.error(t('export.failed'), localizeServerNote(err instanceof Error ? err.message : String(err), t));
    }
  };

  return (
    <div data-find-scope className="h-full bg-jb-bg border-t border-jb-border flex flex-col select-none text-xs">
      {/* 1. DataGrip 탭 헤더 */}
      <FitRow steps={HEAD_STEPS} className="h-8 shrink-0 bg-jb-header border-b border-jb-border flex items-center justify-between px-2 gap-2 whitespace-nowrap">
        <div className="flex items-center space-x-1 h-full min-w-0 group-data-[compact~=scroll]/fit:overflow-x-auto group-data-[compact~=scroll]/fit:overflow-y-hidden">
          {/* 결과 그리드 탭은 따로 가로 스크롤한다 (많아져도 Console/History 탭은 보인다) */}
          <div
            ref={resultTabsRef}
            // 세로 휠로도 가로로 넘긴다
            onWheel={(e) => {
              if (e.deltaY !== 0 && e.currentTarget.scrollWidth > e.currentTarget.clientWidth) e.currentTarget.scrollLeft += e.deltaY;
            }}
            className={`transition-none flex items-center h-full overflow-x-auto overflow-y-hidden ${
              // 탭이 하나면 줄이지 않고, 여럿이면 한 탭이 보일 만큼은 남긴다
              (results?.length ?? 1) > 1 ? 'min-w-[11rem] group-data-[compact~=names]/fit:min-w-[6rem]' : 'shrink-0'
            }`}
          >
          {(results ?? [{ id: '', no: 1, table: tableName, rows: data ? data.total_rows : null, more: hasMore, dirty: false }]).map((r, _i, list) => {
            const isActive = activeTab === 'result' && (!results || r.id === activeResultId);
            const isShown = !results || r.id === activeResultId;
            const closable = !!results && (list.length > 1 || r.rows !== null);
            const select = () => {
              if (!isShown && resultLocked) return;
              if (!isShown) onSelectResult(r.id);
              setActiveTab('result');
            };
            return (
              <div
                key={r.id || 'result'}
                role="tab"
                aria-selected={isActive}
                tabIndex={0}
                data-result-no={r.no}
                onClick={select}
                onKeyDown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), select())}
                // 가운데 버튼 클릭으로 닫기
                onAuxClick={(e) => e.button === 1 && closable && !resultLocked && onCloseResult(r.id)}
                title={!isShown && resultLocked ? t('result.locked') : undefined}
                className={`group shrink-0 flex items-center space-x-1.5 pl-3 ${closable ? 'pr-1.5' : 'pr-3'} h-full font-medium text-xs border-r border-jb-border transition cursor-default focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent ${
                  isActive ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
                } ${!isShown && resultLocked ? 'opacity-60' : ''}`}
              >
                <Table2 className="w-3.5 h-3.5" />
                <span className="transition-none max-w-[160px] group-data-[compact~=names]/fit:max-w-[4rem] truncate" title={[r.table, r.rows !== null && `(${r.rows}${r.more ? '+' : ''})`].filter(Boolean).join(' ') || undefined}>
                  {r.table ? t('bottom.result', { n: r.no, table: r.table }) : t('bottom.resultNoTable', { n: r.no })}
                </span>
                {r.rows !== null && <span className="text-[10px] text-jb-muted font-mono group-data-[compact~=counts]/fit:hidden">({r.rows}{r.more ? '+' : ''})</span>}
                {r.dirty && <span aria-label={t('result.dirty')} title={t('result.dirty')} className="text-jb-grid-edited">*</span>}
                {closable && (
                  <button
                    type="button"
                    aria-label={t('result.close', { n: r.no })}
                    title={resultLocked ? t('result.locked') : t('result.close', { n: r.no })}
                    disabled={resultLocked}
                    onClick={(e) => {
                      e.stopPropagation();
                      onCloseResult(r.id);
                    }}
                    className={`p-0.5 rounded text-jb-muted ${isActive ? '' : 'opacity-0'} group-hover:opacity-100 focus-visible:opacity-100 hover:bg-jb-hover hover:text-jb-text disabled:cursor-not-allowed disabled:hover:bg-transparent`}
                  >
                    <X className="w-3 h-3" />
                  </button>
                )}
              </div>
            );
          })}
          </div>

          <button
            onClick={() => setActiveTab('console')}
            title={t('bottom.console')}
            aria-label={t('bottom.console')}
            className={`shrink-0 flex items-center space-x-1.5 px-3 h-full font-medium text-xs border-r border-jb-border transition ${
              activeTab === 'console' ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <Terminal className="w-3.5 h-3.5" />
            <span className="group-data-[compact~=labels]/fit:hidden">{t('bottom.console')}</span>
          </button>

          <button
            onClick={() => setActiveTab('history')}
            title={t('bottom.history')}
            aria-label={t('bottom.history')}
            className={`shrink-0 flex items-center space-x-1.5 px-3 h-full font-medium text-xs border-r border-jb-border transition ${
              activeTab === 'history' ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <History className="w-3.5 h-3.5" />
            <span className="group-data-[compact~=labels]/fit:hidden">{t('bottom.history')}</span>
          </button>

          {terminalEnabled && (
            <button
              onClick={() => {
                // 열린 터미널이 없으면 기본 셸로 하나 연다 (VS Code 와 같이)
                if (terminalCount === 0) onNewTerminal();
                else setActiveTab('terminal');
              }}
              title={terminalLabel}
              aria-label={terminalLabel}
              className={`shrink-0 flex items-center space-x-1.5 px-3 h-full font-medium text-xs border-r border-jb-border transition ${
                activeTab === 'terminal' ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
              }`}
            >
              <SquareTerminal className="w-3.5 h-3.5" />
              <span className="group-data-[compact~=labels]/fit:hidden">{terminalLabel}</span>
            </button>
          )}

          {multiRun && (
            <button
              onClick={() => setActiveTab('multi')}
              title={`${t('bottom.multi', { n: multiRun.results.length })}\n${multiInfo}\n${multiRun.sql}`}
              aria-label={t('bottom.multi', { n: multiRun.results.length })}
              className={`shrink-0 flex items-center space-x-1.5 px-3 h-full font-medium text-xs border-r border-jb-border transition ${
                activeTab === 'multi' ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
              }`}
            >
              <Layers className="w-3.5 h-3.5" />
              <span className="group-data-[compact~=labels]/fit:hidden">{t('bottom.multi', { n: multiRun.results.length })}</span>
            </button>
          )}
        </div>

        {/* 우측 결과 통계 */}
        {shownData && (
          <div className="shrink-0 flex items-center space-x-3 text-[11px] text-jb-muted font-mono">
            {/* 좁아서 시간을 숨겨도 Rows 의 툴팁에서 볼 수 있다 */}
            <span title={`${t('bottom.rows')}: ${rowsText}\n${timeTitle}`}>
              <span className="group-data-[compact~=rows]/fit:hidden">{t('bottom.rows')}: </span>
              <strong className="text-jb-text">{rowsText}</strong>
            </span>
            <span className="group-data-[compact~=time]/fit:hidden">|</span>
            <span className="group-data-[compact~=time]/fit:hidden" title={timeTitle}>
              {t('bottom.time')}: <strong className="text-jb-success">{shownData.execution_time_ms}ms</strong>
            </span>
            <span className="group-data-[compact~=db]/fit:hidden">|</span>
            <span className="group-data-[compact~=db]/fit:hidden" title={t('bottom.dbTimeTitle')}>
              {t('bottom.dbTime')}: <strong className="text-jb-accent">{dbTimeOf(shownData)}ms</strong>
            </span>
          </div>
        )}
      </FitRow>

      {activeTab === 'terminal' ? (
        <TerminalPanel shells={shells} defaultShellId={defaultShellId} onNew={onNewTerminal} newKey={newTerminalKey} />
      ) : (
      <>
      {/* 2. DataGrip 액션 툴바 */}
      <FitRow
        steps={TOOL_STEPS}
        className="h-7 shrink-0 bg-jb-panel border-b border-jb-border flex items-center justify-between px-2 gap-x-2 text-[11px] whitespace-nowrap data-[compact~=wrap]:h-auto data-[compact~=wrap]:flex-wrap data-[compact~=wrap]:py-0.5"
      >
        {activeTab === 'multi' && multiRun ? (
          <div className="flex items-center space-x-2 min-w-0 text-jb-muted font-mono" title={`${multiInfo}\n${multiRun.sql}`}>
            {/* 보기 방식: 한 그리드 / DB 별 탭 / 차이 */}
            <div className="flex items-center shrink-0 border border-jb-border rounded overflow-hidden font-sans" role="group">
              {(['merged', 'split', 'diff'] as const).map((v) => (
                <button
                  key={v}
                  onClick={() => onMultiViewChange(v)}
                  aria-pressed={multiView === v}
                  aria-label={t(v === 'merged' ? 'bottom.multiMerged' : v === 'split' ? 'bottom.multiSplit' : 'bottom.multiDiff')}
                  title={t(v === 'merged' ? 'bottom.multiMergedTitle' : v === 'split' ? 'bottom.multiSplitTitle' : 'bottom.multiDiffTitle')}
                  className={`flex items-center space-x-1 px-1.5 py-0.5 ${
                    multiView === v ? 'bg-jb-hover text-jb-accent' : 'text-jb-muted hover:text-jb-text hover:bg-jb-hover'
                  }`}
                >
                  {v === 'merged' ? <Rows3 className="w-3 h-3" /> : v === 'split' ? <PanelTop className="w-3 h-3" /> : <GitCompareArrows className="w-3 h-3" />}
                  <span className="group-data-[compact~=labels]/fit:hidden">{t(v === 'merged' ? 'bottom.multiMerged' : v === 'split' ? 'bottom.multiSplit' : 'bottom.multiDiff')}</span>
                </button>
              ))}
            </div>
            {/* SQL 이 먼저 줄고, 그다음 실행 정보가 줄어든다 */}
            <span className="min-w-[5rem] truncate group-data-[compact~=info]/fit:hidden">{multiInfo}</span>
            <span className="shrink-[9999] truncate text-jb-text/70 group-data-[compact~=info]/fit:hidden">{multiRun.sql.replace(/\s+/g, ' ').trim()}</span>
          </div>
        ) : (
        <div className="shrink-0 flex items-center space-x-1">
          <button
            title={editable ? t('bottom.addRow') : t('app.notEditable')}
            onClick={onAddRow}
            disabled={!editable}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
          <button
            title={editable ? t('bottom.deleteRow') : t('app.notEditable')}
            onClick={() => onDeleteRow(selectedRows)}
            disabled={!editable || selectedRows.length === 0}
            className="p-1 text-jb-muted hover:text-jb-error hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
          <button
            title={editable ? t('bottom.duplicateRow') : t('app.notEditable')}
            onClick={() => duplicateRef.current?.()}
            disabled={!editable || selectedRows.length === 0}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <CopyPlus className="w-3.5 h-3.5" />
          </button>
          <button
            title={t('bottom.revert')}
            onClick={onRevert}
            disabled={pendingCount === 0}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <RotateCcw className="w-3.5 h-3.5" />
          </button>

          <div className="h-3 w-px bg-jb-border mx-1" />

          {/* Apply 버튼 */}
          <button
            onClick={onApplyClick}
            title={t('bottom.applyHint')}
            disabled={dirtyCount === 0}
            className={`flex items-center space-x-1 px-2.5 py-0.5 rounded text-[11px] font-bold transition ${
              dirtyCount > 0
                ? 'bg-jb-warn hover:brightness-110 text-jb-bg shadow'
                : 'text-jb-muted opacity-40 cursor-not-allowed'
            }`}
          >
            <Check className="w-3.5 h-3.5" />
            <span>{t('bottom.apply', { n: dirtyCount })}</span>
          </button>
        </div>
        )}

        {/* 필터 및 Export */}
        <div className="shrink-0 ml-auto flex items-center space-x-2">
          {activeTab === 'console' && (
            <button
              title={t(followTail ? 'console.followOnTitle' : 'console.followOffTitle')}
              aria-label={t('console.follow')}
              aria-pressed={followTail}
              onClick={() => setFollowTail((v) => !v)}
              className={`p-1 rounded hover:bg-jb-hover ${
                followTail ? 'text-jb-accent bg-jb-hover' : 'text-jb-muted hover:text-jb-text'
              }`}
            >
              {/* tail -f: 마지막 행을 따라간다 */}
              <ListEnd className="w-3.5 h-3.5" />
            </button>
          )}
          <div className="flex items-center space-x-1 bg-jb-bg border border-jb-border rounded px-1.5 py-0.5">
            <Filter className="w-3 h-3 text-jb-muted" />
            <input
              data-find-input
              type="text"
              placeholder={t('bottom.filterPlaceholder')}
              title={t('bottom.filterPlaceholder')}
              value={filterText}
              onChange={(e) => setFilterText(e.target.value)}
              className="bg-transparent text-[10px] text-jb-text font-mono focus:outline-none transition-none w-36 group-data-[compact~=filter]/fit:w-20"
            />
          </div>
          <div ref={exportMenuRef} className="relative">
            <button
              title={t('bottom.export')}
              onClick={() => setExportMenu((v) => !v)}
              disabled={!shownData || shownData.columns.length === 0}
              className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
            >
              <Download className="w-3.5 h-3.5" />
            </button>
            {exportMenu && (
              <div className="absolute right-0 top-full mt-1 z-30 w-44 whitespace-normal bg-jb-panel border border-jb-border rounded shadow-2xl py-1 text-xs text-jb-text">
                {(['csv', 'tsv', 'json', 'md', 'xlsx'] as const).map((f) => (
                  <button key={f} onClick={() => doExport(f)} className="w-full text-left px-3 py-1.5 hover:bg-jb-hover">
                    {t(`export.${f}`)}
                  </button>
                ))}
                <div className="my-1 border-t border-jb-border" />
                <div className="px-3 py-0.5 text-[10px] text-jb-muted">{t('export.sqlGroup')}</div>
                {(['insert', 'update', 'merge'] as const).map((dml) => {
                  // UPDATE/MERGE 는 결과에 키(PK) 컬럼이 모두 있어야 한다
                  const why = shownSqlTarget ? dmlUnavailable(dml, shownSqlTarget, allCols) : 'noKey';
                  return (
                    <button
                      key={dml}
                      onClick={() => doExportSql(dml)}
                      disabled={!!why}
                      title={why ? t(why === 'noKey' ? 'export.noKey' : 'export.onlyKeys') : undefined}
                      className="w-full text-left px-3 py-1.5 hover:bg-jb-hover disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent"
                    >
                      {t(`export.sql.${dml}`)}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </FitRow>

      {/* 취소한 실행이 어떻게 끝났는지: X 로 지우고, 다음 실행 때 지워진다 */}
      {cancelReport && (activeTab === 'result' || activeTab === 'multi') && (
        <div role="status" data-testid="cancel-report" className="shrink-0 flex items-start gap-1.5 px-2 py-1 bg-jb-panel border-b border-jb-border text-[11px]">
          {cancelReport.warn ? (
            <AlertTriangle className="w-3.5 h-3.5 mt-0.5 shrink-0 text-jb-warn" />
          ) : (
            <Ban className="w-3.5 h-3.5 mt-0.5 shrink-0 text-jb-muted" />
          )}
          <div className="flex-1 min-w-0 max-h-24 overflow-auto select-text text-jb-text whitespace-pre-wrap break-words">
            <div className="font-semibold">{cancelReport.title}</div>
            {cancelReport.lines.map((line, i) => (
              <div key={i}>{line}</div>
            ))}
            {(activeTab === 'multi' || data) && <div className="text-jb-muted">{t('run.cancel.previousBelow')}</div>}
          </div>
          <button
            type="button"
            onClick={onDismissCancelReport}
            title={t('run.cancel.dismiss')}
            aria-label={t('run.cancel.dismiss')}
            className="p-0.5 shrink-0 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      {/* 3. 테이블 그리드 또는 콘솔 본문 */}
      {activeTab === 'history' ? (
        <HistoryPanel
          connections={connections}
          currentConnectionId={currentConnectionId}
          refreshKey={consoleLog.length}
          onInsert={onInsertSql}
          onRun={onRunSql}
          canRun={canRunSql}
        />
      ) : activeTab === 'result' ? (
        <div className="flex-1 min-h-0 bg-jb-bg flex flex-col">
          {planTree && (
            <div role="tablist" aria-label={t('plan.viewLabel')} className="shrink-0 flex items-center h-6 px-1 border-b border-jb-border bg-jb-panel text-[11px]">
              {(['tree', 'raw'] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  role="tab"
                  aria-selected={planView === v}
                  onClick={() => setPlanView(v)}
                  className={`flex items-center gap-1 h-full px-2 border-b-2 ${
                    planView === v ? 'border-jb-accent text-jb-text' : 'border-transparent text-jb-muted hover:text-jb-text hover:bg-jb-hover'
                  }`}
                >
                  {v === 'tree' ? <ListTree className="w-3.5 h-3.5" /> : <Table2 className="w-3.5 h-3.5" />}
                  {t(v === 'tree' ? 'plan.tabTree' : 'plan.tabRaw')}
                </button>
              ))}
            </div>
          )}
          {planTree && planView === 'tree' ? (
            <div className="flex-1 min-h-0">
              <PlanTreeView tree={planTree} />
            </div>
          ) : (
          <div className="flex-1 min-h-0">
          <ResultGrid
            data={data}
            dbKind={dbKind}
            tableName={tableName || null}
            tableSchema={tableSchema}
            dirtyCells={dirtyCells}
            onCellChange={onCellChange}
            onSelectCell={onSelectCell}
            filterText={filterText}
            newRows={newRows}
            deletedRows={deletedRows}
            onNewRowChange={onNewRowChange}
            onSelectedRowsChange={setSelectedRows}
            editable={editable}
            hasMore={hasMore}
            fetching={fetching}
            fetchSize={fetchSize}
            onFetchMore={onFetchMore}
            onFetchAll={onFetchAll}
            onAddRow={onAddRow}
            onAddRows={onAddRows}
            onDeleteRow={onDeleteRow}
            onRevert={onRevert}
            onApply={onApplyClick}
            pendingCount={pendingCount}
            onBeforeEdit={onBeforeGridEdit}
            onUndo={onUndo}
            onRedo={onRedo}
            canUndo={canUndo}
            canRedo={canRedo}
            primaryKeys={primaryKeys}
            notice={notice}
            exportRef={exportRef}
            duplicateRef={duplicateRef}
            stateKey={gridStateKey}
            initialActive={gridActive}
            onActiveCellChange={onGridActiveChange}
          />
          </div>
          )}
        </div>
      ) : activeTab === 'multi' && multiRun && merged ? (
        <div className="flex-1 min-h-0 flex flex-col bg-jb-bg">
          {/* 실패한 대상: 누르면 DB 별 탭에서 오류를 본다 */}
          {multiFailed.length > 0 && (
            <div className="shrink-0 flex items-center flex-wrap gap-1 px-2 py-1 bg-jb-panel border-b border-jb-border text-[11px]">
              <AlertCircle className="w-3 h-3 text-jb-error shrink-0" />
              <span className="text-jb-muted">{t('bottom.multiFailed')}:</span>
              {multiFailed.map((r) => (
                <button
                  key={r.connectionId}
                  title={r.error ?? undefined}
                  onClick={() => {
                    setMultiIdx(multiRun.results.indexOf(r));
                    onMultiViewChange('split');
                  }}
                  className="px-1.5 py-0.5 rounded text-jb-text hover:bg-jb-hover underline decoration-dotted"
                >
                  {r.connectionName}
                </button>
              ))}
            </div>
          )}
          <div className="flex-1 min-h-0">
            {mergedData ? (
              <ResultGrid
                key={`${multiSeq}-merged`}
                dbKind={mergedKind}
                data={mergedData}
                dirtyCells={NO_DIRTY}
                onCellChange={noop}
                onSelectCell={onSelectCell}
                filterText={filterText}
                newRows={NO_NEW_ROWS}
                deletedRows={NO_DELETED}
                onNewRowChange={noop}
                onSelectedRowsChange={noop}
                editable={false}
                hasMore={false}
                fetching={false}
                fetchSize={fetchSize}
                onFetchMore={noop}
                onFetchAll={noop}
                primaryKeys={NO_KEYS}
                notice={null}
                exportRef={exportRef}
              />
            ) : (
              <div className="p-3 text-[11px] text-jb-muted">{t('bottom.multiNoData')}</div>
            )}
          </div>
        </div>
      ) : activeTab === 'multi' && multiRun && multiView === 'diff' ? (
        <MultiDiffView
          key={multiSeq}
          run={multiRun}
          connections={connections}
          options={multiDiff}
          onOptionsChange={onMultiDiffChange}
          filterText={filterText}
        />
      ) : activeTab === 'multi' && multiRun ? (
        <div className="flex-1 min-h-0 flex flex-col bg-jb-bg">
          {/* DB 별 결과 선택 */}
          <div className="h-7 shrink-0 flex items-center overflow-x-auto bg-jb-panel border-b border-jb-border">
            {multiRun.results.map((r, i) => (
              <button
                key={r.connectionId}
                onClick={() => setMultiIdx(i)}
                title={r.error ?? undefined}
                className={`shrink-0 flex items-center space-x-1.5 px-3 h-full text-[11px] border-r border-jb-border ${
                  i === multiIdx ? 'bg-jb-bg text-jb-text border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text hover:bg-jb-hover'
                }`}
              >
                <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: r.color }} />
                <span>{r.connectionName}</span>
                {r.success && r.data ? (
                  <span className="text-[10px] text-jb-muted font-mono">({r.data.total_rows})</span>
                ) : (
                  <AlertCircle className="w-3 h-3 text-jb-error" />
                )}
              </button>
            ))}
          </div>
          <div className="flex-1 min-h-0">
            {multiSel?.success && multiSel.data ? (
              <ResultGrid
                key={`${multiSeq}-${multiIdx}`}
                dbKind={kindOfConn(multiSel?.connectionId)}
                data={multiSel.data}
                dirtyCells={NO_DIRTY}
                onCellChange={noop}
                onSelectCell={onSelectCell}
                filterText={filterText}
                newRows={NO_NEW_ROWS}
                deletedRows={NO_DELETED}
                onNewRowChange={noop}
                onSelectedRowsChange={noop}
                editable={false}
                hasMore={false}
                fetching={false}
                fetchSize={fetchSize}
                onFetchMore={noop}
                onFetchAll={noop}
                primaryKeys={NO_KEYS}
                notice={null}
                exportRef={exportRef}
              />
            ) : (
              <div className="p-3 font-mono text-[11px] select-text">
                <div className="text-jb-error font-semibold mb-1">{t('bottom.multiFailed')}: {multiSel?.connectionName}</div>
                <pre className="whitespace-pre-wrap text-jb-text">{multiSel?.error}</pre>
              </div>
            )}
          </div>
        </div>
      ) : (
        <div ref={consoleRef} className="flex-1 overflow-auto p-3 font-mono text-[11px] text-jb-text bg-jb-bg leading-relaxed select-text">
          <div className="text-jb-muted">{t('bottom.consoleHeader')}</div>
          <div className={connectionName ? 'text-jb-success' : 'text-jb-muted'}>
            {connectionName ? t('bottom.consoleConnection', { name: connectionName }) : t('bottom.consoleNoConnection')}
          </div>
          {consoleLog.length > 0 && (
            <button onClick={onClearConsole} className="float-right text-[10px] text-jb-muted hover:text-jb-text">
              {t('console.clear')}
            </button>
          )}
          {consoleLog.map((e) => (
            <div key={e.id} className="mt-2">
              <div className={e.kind === 'error' ? 'text-jb-error' : e.kind === 'apply' || e.warn ? 'text-jb-warn' : e.kind === 'cancel' ? 'text-jb-text' : 'text-jb-muted'}>
                [{e.time}]{' '}
                {e.kind === 'query' &&
                  (isDml(e.sql)
                    ? t('console.dml', { ms: e.ms ?? 0, n: e.affected ?? 0 })
                    : t('console.query', { ms: e.ms ?? 0, rows: e.rows ?? 0 }))}
                {e.kind === 'apply' && t(e.uncommitted ? 'console.applyUncommitted' : 'console.apply', { n: e.affected ?? 0 })}
                {e.kind === 'error' && t('console.error', { error: e.error ?? '' })}
                {e.kind === 'cancel' && <span className="whitespace-pre-wrap">{t('console.cancel', { text: e.error ?? '' })}</span>}
                {e.kind === 'fetch' && t('console.fetch', { n: e.rows ?? 0, total: e.total ?? 0 })}
              </div>
              {e.sql && <pre className="whitespace-pre-wrap text-jb-text">{e.sql}</pre>}
            </div>
          ))}
          {dirtyCount > 0 && (
            <div className="text-jb-warn mt-1">
              {t('bottom.consoleGrid', { n: dirtyCount })}
            </div>
          )}
        </div>
      )}
      </>
      )}
    </div>
  );
});
