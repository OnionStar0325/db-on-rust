import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { AlertCircle, ArrowDown, ArrowUp, ChevronDown, Copy, Filter, GitCompareArrows, Pencil, Plus, RotateCcw, Trash2, X } from 'lucide-react';
import { DatabaseKind, DataValue, QueryResult, RecordField } from '../types';
import { MessageKey, useI18n } from '../i18n';
import { parseEdited, rawOf, textOf, valuesEqual } from '../utils/dataValue';
import type { ExportTable } from '../utils/exportResult';
import { parseTsv } from '../utils/tsv';
import { toSqlInList } from '../utils/sqlInList';
import { DmlKind, dmlUnavailable, generateDml, keyColumnsOf } from '../utils/sqlGenerate';
import type { CompareRecord } from '../utils/rowCompare';
import { RowCompareModal } from './RowCompareModal';
import { GotoColumn } from './GotoColumn';
import { ContextMenu, ContextMenuState, MenuItem } from './ContextMenu';

type SortDir = 'asc' | 'desc';
type FilterOp = 'contains' | 'equals' | 'notEquals' | 'gt' | 'gte' | 'lt' | 'lte' | 'isNull' | 'notNull';

interface SortSpec {
  col: number;
  dir: SortDir;
}
interface FilterSpec {
  op: FilterOp;
  value: string;
}
export interface Cell {
  row: number; // 원본 rows 인덱스 (정렬/필터와 무관하게 안정적)
  col: number;
}

const FILTER_OPS: FilterOp[] = ['contains', 'equals', 'notEquals', 'gt', 'gte', 'lt', 'lte', 'isNull', 'notNull'];
const DEFAULT_WIDTH = 160;
const MIN_WIDTH = 48;
const PAGE_STEP = 10;
/** 행 번호(#) 컬럼 너비 */
const ROWNUM_WIDTH = 44;
/** 실제 행 높이를 재기 전 사용하는 추정값 (px) */
const DEFAULT_ROW_HEIGHT = 29;
/** 가상 스크롤: 화면 위/아래로 미리 그려 둘 행 수의 최소값 (실제로는 한 화면 분량과 비교해 큰 쪽) */
const OVERSCAN = 20;
/** 한 번에 비교할 수 있는 최대 행 수 (팝업의 가로 칸 수) */
const MAX_COMPARE = 50;

/* ------------------------------------------------------------------ 값 유틸 */

const isNumeric = (s: string) => s.trim() !== '' && !Number.isNaN(Number(s));

/** null 은 방향과 무관하게 항상 마지막 */
const compareCells = (a: DataValue, b: DataValue, dir: SortDir): number => {
  const x = rawOf(a);
  const y = rawOf(b);
  if (x === null && y === null) return 0;
  if (x === null) return 1;
  if (y === null) return -1;
  let r: number;
  if (typeof x === 'number' && typeof y === 'number') r = x - y;
  else r = textOf(a).localeCompare(textOf(b), undefined, { numeric: true, sensitivity: 'base' });
  return dir === 'asc' ? r : -r;
};

const matchesFilter = (cell: DataValue, f: FilterSpec): boolean => {
  const isNull = rawOf(cell) === null;
  if (f.op === 'isNull') return isNull;
  if (f.op === 'notNull') return !isNull;
  if (isNull) return false;

  const text = textOf(cell);
  const v = f.value;
  if (f.op === 'contains') return text.toLowerCase().includes(v.toLowerCase());

  const bothNumeric = isNumeric(text) && isNumeric(v);
  const cmp = bothNumeric ? Number(text) - Number(v) : text.localeCompare(v, undefined, { sensitivity: 'base' });
  switch (f.op) {
    case 'equals': return cmp === 0;
    case 'notEquals': return cmp !== 0;
    case 'gt': return cmp > 0;
    case 'gte': return cmp >= 0;
    case 'lt': return cmp < 0;
    case 'lte': return cmp <= 0;
    default: return true;
  }
};

/* ------------------------------------------------------------------ 컴포넌트 */

interface ResultGridProps {
  data: QueryResult | null;
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  onCellChange: (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => void;
  /** 셀 선택. refresh 가 true 면 사용자가 고른 것이 아니라 새 결과로 같은 셀의 값을 다시 알린 것 */
  onSelectCell: (colName: string, value: DataValue, record: RecordField[], refresh?: boolean) => void;
  /** 툴바의 전체 클라이언트 필터 (모든 컬럼 값에서 부분 일치) */
  filterText: string;
  /** 추가 예정(INSERT) 행들 — 표 맨 아래에 표시 */
  newRows: DataValue[][];
  /** 삭제 예정(DELETE) 으로 표시된 원본 행 인덱스 */
  deletedRows: Set<number>;
  onNewRowChange: (newRowIndex: number, colIndex: number, value: DataValue) => void;
  /** 선택 행들: 셀 영역이면 걸친 행 모두(화면 순서), 아니면 선택 셀의 행 (원본 rows 길이 이상이면 새 행) */
  onSelectedRowsChange: (rows: number[]) => void;
  /** 서버 커서에 더 가져올 행이 남았는지 */
  hasMore: boolean;
  fetching: boolean;
  fetchSize: number;
  onFetchMore: () => void;
  onFetchAll: () => void;
  /** 편집 가능 여부 (단일 테이블 SELECT 이고 키 컬럼이 모두 포함된 경우) */
  editable: boolean;
  /** 테이블의 키 컬럼 이름들 (헤더에 키 아이콘 표시) */
  primaryKeys: string[];
  /** 편집 불가 사유 안내 */
  notice: string | null;
  /**
   * 내보내기용 데이터 함수를 여기에 등록한다 (상위의 Export 버튼이 호출).
   * 필터/정렬이 반영된 행 순서, 값은 DB 원본 값 (적용 전인 셀 수정/추가 행은 제외).
   */
  exportRef?: React.MutableRefObject<(() => ExportTable) | null>;
  /** 선택 위치를 따로 보관하는 단위 (콘솔 탭 ID). 바뀌면 그 탭의 선택 위치(initialActive)로 바꾼다 */
  stateKey?: string;
  /** 처음 그릴 때와 stateKey 가 바뀔 때 복원할 선택 셀 */
  initialActive?: Cell | null;
  /** 선택 셀이 바뀔 때마다 알림 (상위가 탭별로 보관) */
  onActiveCellChange?: (cell: Cell | null) => void;
  /** 우클릭 메뉴의 행 편집 항목 (툴바 버튼과 같은 동작). 없으면 메뉴에 표시하지 않는다 */
  onAddRow?: () => void;
  onDeleteRow?: (rows: number[]) => void;
  onRevert?: () => void;
  /** 적용 전 변경 수 (되돌리기 항목 활성화) */
  pendingCount?: number;
  /** 결과를 만든 DB 종류 (IN 조건 값 복사의 리터럴 형식). 모르면 custom (따옴표 문자열) */
  dbKind?: DatabaseKind;
  /** 결과 테이블 (INSERT/UPDATE/MERGE 문 복사). 모르면 null (INSERT 는 자리표시 테이블) */
  tableName?: string | null;
  tableSchema?: string | null;
}

/** 컬럼 메타의 data_type → 편집 입력 해석용 기준 값 */
const typeHint = (dataType: string | Record<string, unknown>): DataValue => {
  const name = (typeof dataType === 'string' ? dataType : Object.keys(dataType)[0] ?? '').toLowerCase();
  if (/int|serial/.test(name)) return { type: 'Int', value: 0 };
  if (/float|double|decimal|numeric|real/.test(name)) return { type: 'Float', value: 0 };
  if (/bool/.test(name)) return { type: 'Bool', value: false };
  if (/json/.test(name)) return { type: 'Json', value: {} };
  if (/date|time/.test(name)) return { type: 'DateTime', value: '' };
  return { type: 'Text', value: '' };
};

const NULL_VALUE: DataValue = { type: 'Null' };

/** 행이 부르는 그리드 동작. 매 렌더 최신 함수로 바꿔 끼우는 ref 로 넘겨서 행의 props 를 안정적으로 유지한다 */
interface RowHandlers {
  pickByClick: (row: number, e: React.MouseEvent, fromRowNumber: boolean) => void;
  select: (row: number, col: number, extend?: boolean) => void;
  cellMouseDown: (row: number, col: number, e: React.MouseEvent) => void;
  activeCol: () => number;
  startEdit: (row: number, col: number) => void;
  openCellMenu: (e: React.MouseEvent, row: number, col: number) => void;
  setEditValue: (v: string) => void;
  commitEdit: () => void;
  cancelEdit: () => void;
}

interface GridRowProps {
  rIdx: number;
  displayIdx: number;
  values: DataValue[];
  columns: QueryResult['columns'];
  dirtyCells: ResultGridProps['dirtyCells'];
  isNew: boolean;
  isDeleted: boolean;
  isPicked: boolean;
  /** 이 행이 선택 행이면 선택 컬럼, 아니면 null */
  activeCol: number | null;
  /** 이 행에서 편집 중인 컬럼, 아니면 null */
  editCol: number | null;
  /** 이 행이 영역 선택 안이면 선택 컬럼 구간 [selFrom, selTo], 아니면 둘 다 null */
  selFrom: number | null;
  selTo: number | null;
  /** 편집 중인 값 (이 행을 편집할 때만 의미 있음) */
  editValue: string;
  pickHint: string;
  h: React.MutableRefObject<RowHandlers>;
  /** 그릴 컬럼 인덱스 (가로 가상 스크롤). 같은 구간이면 같은 배열 객체 */
  visibleCols: number[];
  /** 그리지 않은 왼쪽/오른쪽 컬럼들의 너비 합 (빈 칸으로 채움) */
  leftPad: number;
  rightPad: number;
}

/**
 * 결과 그리드의 한 행. props 가 같으면 다시 그리지 않는다.
 * 스크롤로 그리기 구간이 바뀌면 새로 들어온 행만, 선택이 바뀌면 이전/새 선택 행만 다시 그린다.
 */
const GridRow = React.memo(function GridRow({
  rIdx, displayIdx, values, columns, dirtyCells, isNew, isDeleted, isPicked, activeCol, editCol, selFrom, selTo, editValue,
  pickHint, h, visibleCols, leftPad, rightPad,
}: GridRowProps) {
  const isActiveRow = activeCol !== null;
  return (
    <tr
      data-row={rIdx}
      data-editing={editCol !== null ? '' : undefined}
      aria-selected={isPicked || undefined}
      className={`border-b border-jb-border/40 ${
        isDeleted ? 'bg-red-950/30 line-through text-red-400' : isNew ? 'bg-emerald-950/30' : isPicked ? 'bg-jb-accent/15' : 'hover:bg-jb-hover/60'
      }`}
    >
      <td
        onClick={(e) => {
          h.current.pickByClick(rIdx, e, true);
          h.current.select(rIdx, h.current.activeCol());
        }}
        title={pickHint}
        onContextMenu={(e) => h.current.openCellMenu(e, rIdx, h.current.activeCol())}
        className={`p-1.5 border-r border-jb-border/40 text-center text-[10px] cursor-pointer ${
          isPicked ? 'bg-jb-accent/30 text-jb-text font-bold' : 'bg-jb-panel/30'
        } ${!isPicked && isActiveRow ? 'text-jb-accent font-bold' : !isPicked ? 'text-jb-muted' : ''}`}
      >
        {isNew ? '+' : isDeleted ? '−' : displayIdx + 1}
      </td>
      {leftPad > 0 && <td aria-hidden="true" style={{ padding: 0, border: 0 }} />}
      {visibleCols.map((cIdx) => {
        const cell = values[cIdx] ?? NULL_VALUE;
        const colName = columns[cIdx].name;
        const cellKey = `${rIdx}_${colName}`;
        const isDirty = !isNew && !isDeleted && !!dirtyCells[cellKey];
        const current = isDirty ? dirtyCells[cellKey].current : cell;
        const isActive = activeCol === cIdx;
        const inRange = selFrom !== null && selTo !== null && cIdx >= selFrom && cIdx <= selTo;
        const bg = isActive ? 'bg-jb-accent/10' : inRange ? 'bg-jb-accent/25' : isDirty ? 'bg-amber-950/40' : '';

        return (
          <td
            key={cIdx}
            data-cell={`${rIdx}_${cIdx}`}
            // 셀 선택은 mousedown 에서 한다 (드래그로 영역 선택). click 은 비교용 행 선택만 맡는다
            onMouseDown={(e) => h.current.cellMouseDown(rIdx, cIdx, e)}
            onClick={(e) => {
              h.current.pickByClick(rIdx, e, false);
              if (e.ctrlKey || e.metaKey) h.current.select(rIdx, cIdx);
            }}
            onDoubleClick={() => h.current.startEdit(rIdx, cIdx)}
            onContextMenu={(e) => h.current.openCellMenu(e, rIdx, cIdx)}
            className={`p-1.5 border-r border-jb-border/40 overflow-hidden text-ellipsis whitespace-nowrap cursor-cell ${
              isDirty ? 'text-amber-300 font-semibold' : 'text-jb-text'
            } ${bg} ${isActive ? 'outline outline-2 -outline-offset-2 outline-jb-accent' : ''}`}
          >
            {editCol === cIdx ? (
              <input
                autoFocus
                type="text"
                value={editValue}
                onChange={(e) => h.current.setEditValue(e.target.value)}
                onBlur={() => h.current.commitEdit()}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (e.key === 'Enter') h.current.commitEdit();
                  if (e.key === 'Escape') h.current.cancelEdit();
                }}
                className="w-full bg-jb-panel border border-jb-accent px-1 py-0.5 rounded text-white font-mono text-[11px] focus:outline-none"
              />
            ) : current.type === 'Null' ? (
              <span className="text-jb-muted italic text-[10px]">null</span>
            ) : (
              // 툴팁(전체 값)은 마우스를 올렸을 때 붙인다 (그리드 onMouseOver). 모든 셀에 값 사본을 두지 않기 위해
              <span>{textOf(current)}</span>
            )}
          </td>
        );
      })}
      {rightPad > 0 && <td aria-hidden="true" style={{ padding: 0, border: 0 }} />}
    </tr>
  );
});

// props 가 같으면 다시 그리지 않는다 (상위 패널의 무관한 상태 변경과 분리)
export const ResultGrid = React.memo(function ResultGrid({
  data, dirtyCells, onCellChange, onSelectCell, filterText, newRows, deletedRows, onNewRowChange, onSelectedRowsChange,
  editable, primaryKeys, notice, hasMore, fetching, fetchSize, onFetchMore, onFetchAll, exportRef,
  stateKey, initialActive, onActiveCellChange, onAddRow, onDeleteRow, onRevert, pendingCount = 0, dbKind = 'custom', tableName = null, tableSchema = null,
}: ResultGridProps) {
  const { t } = useI18n();
  const containerRef = useRef<HTMLDivElement>(null);
  const headRef = useRef<HTMLTableSectionElement>(null);
  // 고정 헤더의 실제 높이 (scroll-padding). 글꼴·확대 비율에 따라 28px 보다 조금 클 수 있다
  const [headHeight, setHeadHeight] = useState(28);

  // ---- 가상 스크롤 상태: 보이는 구간의 행만 DOM 에 그린다 (모든 행 높이는 같다고 본다)
  const [rowHeight, setRowHeight] = useState(DEFAULT_ROW_HEIGHT);
  // 그리기 구간의 기준 행 (view 내 위치). 스크롤할 때마다 바꾸지 않고 블록(한 화면 분량) 단위로만 바꿔서,
  // 위/아래에 미리 그려 둔 버퍼 안에서 스크롤하는 동안은 다시 그리지 않는다.
  const [firstRow, setFirstRow] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(600);
  const [viewportWidth, setViewportWidth] = useState(1200);
  // 가로 그리기 구간의 기준 위치(px). 세로와 같이 블록(한 화면 너비) 단위로만 바꾼다
  const [colBase, setColBase] = useState(0);

  const [widths, setWidths] = useState<Record<number, number>>({});
  const [sorts, setSorts] = useState<SortSpec[]>([]);
  const [filters, setFilters] = useState<Record<number, FilterSpec>>({});
  // 처음 그릴 때는 보관된 선택 위치에서 시작한다 (결과 패널을 다시 열었을 때 등)
  const [active, setActive] = useState<Cell | null>(() => {
    const r = data?.rows.length ?? 0;
    const c = data?.columns.length ?? 0;
    return initialActive && initialActive.row < r + newRows.length && initialActive.col < c ? initialActive : null;
  });
  // 영역 선택의 고정 모서리. 다른 모서리는 active (Shift+클릭·Shift+방향키·드래그로 옮긴다). null 이면 영역 없음.
  // fullRows 면 컬럼과 상관없이 걸친 행의 모든 컬럼이 영역이다 (Shift+Space 행 선택. Shift 로 넓혀도 유지)
  const [anchor, setAnchor] = useState<(Cell & { fullRows?: boolean }) | null>(null);
  // 마우스 드래그로 영역을 고르는 중인지
  const dragging = useRef(false);
  const [editing, setEditing] = useState<Cell | null>(null);
  const [editValue, setEditValue] = useState('');
  const [menu, setMenu] = useState<{ x: number; y: number; col: number } | null>(null);
  const [gotoOpen, setGotoOpen] = useState(false);
  // 비교용 다중 행 선택 (원본 rows 인덱스, 새 행은 rows.length 이상). Ctrl/Shift+클릭, Shift+↑↓
  const [picked, setPicked] = useState<Set<number>>(() => new Set());
  const pickAnchor = useRef<number | null>(null);
  const [compare, setCompare] = useState<CompareRecord[] | null>(null);
  const [cellMenu, setCellMenu] = useState<ContextMenuState | null>(null);

  const columns = data?.columns ?? [];
  const rows = data?.rows ?? [];

  // 컬럼 구성이 바뀌면 크기/정렬/필터/선택 초기화 (같은 컬럼 재실행이면 유지).
  // 처음 그릴 때는 건너뛴다 (복원한 선택 위치를 지우지 않도록)
  const signature = columns.map((c) => c.name).join('\u0001');
  const resetSignature = useRef(signature);
  useEffect(() => {
    if (resetSignature.current === signature) return;
    resetSignature.current = signature;
    setWidths({});
    setSorts([]);
    setFilters({});
    setActive(null);
    setAnchor(null);
    setEditing(null);
    setMenu(null);
    setCellMenu(null);
    setPicked(new Set());
  }, [signature]);

  useEffect(() => {
    setActive((a) => (a && a.row < rows.length + newRows.length ? a : null));
    setAnchor((a) => (a && a.row < rows.length + newRows.length ? a : null));
    const total = rows.length + newRows.length;
    setPicked((p) => ([...p].every((r) => r < total) ? p : new Set([...p].filter((r) => r < total))));
  }, [rows.length, newRows.length]);

  // 새 결과(재조회, 더 불러오기)가 오면 선택이 유지되는 경우(컬럼 구성이 같고 그 행이 남아 있음)
  // 같은 셀의 새 값을 바로 알린다. 선택이 풀리는 경우는 상위가 이미 비워 두었다.
  // 탭 전환으로 결과가 바뀐 경우는 아래 탭 전환 처리가 맡는다 (상위가 그 탭의 선택값을 복원한다).
  const prevSignature = useRef(signature);
  const prevKey = useRef(stateKey);
  useEffect(() => {
    const sameColumns = prevSignature.current === signature;
    prevSignature.current = signature;
    if (prevKey.current !== stateKey) return;
    if (!data || !sameColumns || !active || active.row >= rows.length + newRows.length || active.col >= columns.length) return;
    const record: RecordField[] = columns.map((c, i) => ({ name: c.name, value: effectiveCell(active.row, i) }));
    onSelectCell(columns[active.col].name, effectiveCell(active.row, active.col), record, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data]);

  // 탭 전환: 그 탭에 보관된 선택 위치로 바꾼다 (위의 초기화보다 나중에 실행되어야 한다)
  useEffect(() => {
    if (prevKey.current === stateKey) return;
    prevKey.current = stateKey;
    const valid = initialActive && initialActive.row < rows.length + newRows.length && initialActive.col < columns.length;
    setActive(valid ? initialActive : null);
    setAnchor(null);
    setEditing(null);
    setPicked(new Set());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stateKey]);

  // 선택 셀을 상위에 알림 (탭별 보관)
  useEffect(() => {
    onActiveCellChange?.(active);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active?.row, active?.col]);

  const isKey = (name: string, flagged: boolean) =>
    flagged || primaryKeys.some((k) => k.toLowerCase() === name.toLowerCase());

  const isNewRow = (row: number) => row >= rows.length;
  const rowValues = (row: number): DataValue[] => (isNewRow(row) ? newRows[row - rows.length] ?? [] : rows[row].values);

  const effectiveCell = (row: number, col: number): DataValue => {
    if (isNewRow(row)) return newRows[row - rows.length]?.[col] ?? { type: 'Null' };
    const key = `${row}_${columns[col]?.name}`;
    return dirtyCells[key]?.current ?? rows[row].values[col];
  };

  /* ---- 표시 행 계산: 필터 → 정렬 */
  const filteredView = useMemo(() => {
    const needle = filterText.trim().toLowerCase();
    const colFilters = Object.entries(filters).map(([c, f]) => [Number(c), f] as const);
    let idx = rows.map((_, i) => i);

    if (needle) {
      idx = idx.filter((i) => rows[i].values.some((v) => textOf(v).toLowerCase().includes(needle)));
    }
    if (colFilters.length) {
      idx = idx.filter((i) => colFilters.every(([c, f]) => matchesFilter(rows[i].values[c], f)));
    }
    if (sorts.length) {
      idx = [...idx].sort((a, b) => {
        for (const s of sorts) {
          const r = compareCells(rows[a].values[s.col], rows[b].values[s.col], s.dir);
          if (r !== 0) return r;
        }
        return a - b; // 안정 정렬
      });
    }
    return idx;
  }, [rows, filters, sorts, filterText]);

  // 새 행은 필터/정렬과 무관하게 맨 아래에 항상 표시
  const view = useMemo(
    () => [...filteredView, ...newRows.map((_, k) => rows.length + k)],
    [filteredView, newRows, rows.length],
  );

  // 내보내기: 현재 필터/정렬 순서의 DB 원본 값
  useEffect(() => {
    if (!exportRef) return;
    exportRef.current = () => ({
      columns: columns.map((c) => c.name),
      rows: filteredView.map((i) => rows[i].values),
      types: columns.map((c) => c.raw_type_name ?? ''),
      keys: columns.map((c) => !!c.is_primary_key),
    });
    return () => {
      exportRef.current = null;
    };
  }, [exportRef, columns, rows, filteredView]);

  // 행이 새로 추가되면 그 행의 첫 셀을 선택
  const prevNewLen = useRef(newRows.length);
  useEffect(() => {
    if (newRows.length > prevNewLen.current && columns.length) {
      setActive({ row: rows.length + newRows.length - 1, col: 0 });
      containerRef.current?.focus();
    }
    prevNewLen.current = newRows.length;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [newRows.length]);

  /* ---- 선택 / 스크롤 */
  // extend 면 영역 선택을 넓힌다 (고정 모서리가 없으면 지금 선택 셀이 고정 모서리). 아니면 영역을 푼다
  const select = (row: number, col: number, extend = false) => {
    if (extend) setAnchor((a) => a ?? active ?? { row, col });
    else setAnchor(null);
    setActive({ row, col });
    const record: RecordField[] = columns.map((c, i) => ({ name: c.name, value: effectiveCell(row, i) }));
    onSelectCell(columns[col].name, effectiveCell(row, col), record);
  };

  /* ---- 셀 영역 선택 */
  // 영역: view 위치 [top, bottom] × 컬럼 [left, right]. 한 셀뿐이거나 고정 모서리 행이 화면에 없으면 null
  const range = useMemo(() => {
    if (!anchor || !active) return null;
    if (!anchor.fullRows && anchor.row === active.row && anchor.col === active.col) return null;
    const a = view.indexOf(anchor.row);
    const b = view.indexOf(active.row);
    if (a < 0 || b < 0 || anchor.col >= columns.length || active.col >= columns.length) return null;
    return {
      top: Math.min(a, b),
      bottom: Math.max(a, b),
      left: anchor.fullRows ? 0 : Math.min(anchor.col, active.col),
      right: anchor.fullRows ? columns.length - 1 : Math.max(anchor.col, active.col),
    };
  }, [anchor, active, view, columns.length]);

  // 선택 행들 (셀 영역이면 걸친 행 모두)
  const selectedRows = useMemo(
    () => (range ? view.slice(range.top, range.bottom + 1) : active ? [active.row] : []),
    [range, view, active],
  );
  // 선택 행을 상위(툴바의 행 삭제 버튼)에 알림. 행 구성이 같으면 다시 알리지 않는다
  const selectedRowsKey = selectedRows.join(',');
  useEffect(() => {
    onSelectedRowsChange(selectedRows);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedRowsKey]);

  const inRange = (row: number, col: number) => {
    if (!range) return false;
    const p = view.indexOf(row);
    return p >= range.top && p <= range.bottom && col >= range.left && col <= range.right;
  };

  // 셀 mousedown: 수정키 없으면 그 셀을 선택하고 드래그 영역 선택을 시작, Shift 면 영역을 그 셀까지 넓힌다.
  // Ctrl/Cmd+클릭(비교용 행 선택)은 click 에서 처리한다.
  const cellMouseDown = (row: number, col: number, e: React.MouseEvent) => {
    if (e.button !== 0 || e.ctrlKey || e.metaKey) return;
    if (editing && editing.row === row && editing.col === col) return; // 편집 입력창 안 클릭
    e.preventDefault(); // 드래그 중 텍스트 선택 방지. 그 대신 포커스를 직접 옮긴다 (편집 중이면 입력창 blur 로 확정)
    focusGrid();
    select(row, col, e.shiftKey);
    dragging.current = true;
  };
  useEffect(() => {
    const up = () => {
      dragging.current = false;
    };
    window.addEventListener('mouseup', up);
    return () => window.removeEventListener('mouseup', up);
  }, []);

  /* ---- 비교용 다중 행 선택 */
  // 클릭: Ctrl/Cmd 는 행 추가·제거, Shift 는 기준 행부터 범위(Ctrl 과 함께면 기존 선택에 더함).
  // 수정키 없는 클릭은 행 번호 칸이면 그 행만, 데이터 칸이면 선택 해제.
  // 데이터 칸의 Shift+클릭은 셀 영역 선택이므로 행을 고르지 않는다.
  const pickByClick = (row: number, e: React.MouseEvent, fromRowNumber: boolean) => {
    const toggle = e.ctrlKey || e.metaKey;
    if (e.shiftKey && !fromRowNumber && !toggle) return;
    if (e.shiftKey && pickAnchor.current !== null && view.includes(pickAnchor.current)) {
      e.preventDefault(); // Shift+클릭의 텍스트 선택 방지
      const a = view.indexOf(pickAnchor.current);
      const b = view.indexOf(row);
      const range = view.slice(Math.min(a, b), Math.max(a, b) + 1);
      setPicked((p) => new Set(toggle ? [...p, ...range] : range));
      return;
    }
    pickAnchor.current = row;
    if (toggle) {
      setPicked((p) => {
        // 처음 Ctrl+클릭할 때는 지금 보고 있는 행도 함께 넣는다
        const next = new Set(p.size === 0 && active && active.row !== row ? [active.row] : p);
        if (next.has(row)) next.delete(row);
        else next.add(row);
        return next;
      });
    } else {
      setPicked(fromRowNumber ? new Set([row]) : new Set());
    }
  };

  // 화면 순서대로 정렬한 선택 행
  const pickedInOrder = () => view.filter((r) => picked.has(r));
  // 비교 대상: 고른 행이 있으면 그 행들, 없으면 셀 영역에 걸친 행들
  const compareRows = () => (picked.size > 0 || !range ? pickedInOrder() : view.slice(range.top, range.bottom + 1));

  const openCompare = () => {
    const sel = compareRows();
    if (sel.length < 2 || sel.length > MAX_COMPARE) return;
    setCompare(
      sel.map((r) => ({
        label: isNewRow(r) ? `+${r - rows.length + 1}` : `#${view.indexOf(r) + 1}`,
        values: columns.map((_c, i) => effectiveCell(r, i)),
      })),
    );
  };

  // 선택 셀이 보이도록 스크롤.
  // 셀이 DOM 에 있으면 scrollIntoView 로 정확히 맞추고, 가상 스크롤로 아직 그려지지 않았으면
  // 위치를 계산해 근처로 스크롤한 뒤 그려진 다음 렌더에서 다시 정확히 맞춘다(revealPending).
  const revealPending = useRef(false);
  const revealActiveCell = (): boolean => {
    if (!active) return false;
    const cell = containerRef.current?.querySelector(`[data-cell="${active.row}_${active.col}"]`);
    cell?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    return !!cell;
  };
  useLayoutEffect(() => {
    if (revealPending.current && revealActiveCell()) revealPending.current = false;
  });
  useEffect(() => {
    const el = containerRef.current;
    revealPending.current = false;
    if (!active || !el) return;
    if (revealActiveCell()) return;
    const pos = view.indexOf(active.row);
    if (pos >= 0) {
      revealPending.current = true;
      // 행 영역은 고정 헤더 바로 아래부터 시작하므로 행 위치 = pos * rowHeight (scrollTop 기준)
      const top = pos * rowHeight;
      const bodyHeight = el.clientHeight - (headRef.current?.offsetHeight ?? 0);
      if (top < el.scrollTop) el.scrollTop = top;
      else if (top + rowHeight > el.scrollTop + bodyHeight) el.scrollTop = top + rowHeight - bodyHeight;
    }
    let left = ROWNUM_WIDTH;
    for (let i = 0; i < active.col; i++) left += widthOf(i);
    const right = left + widthOf(active.col);
    if (left < el.scrollLeft) el.scrollLeft = left;
    else if (right > el.scrollLeft + el.clientWidth) el.scrollLeft = Math.min(left, right - el.clientWidth);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);

  const focusGrid = () => containerRef.current?.focus();

  /* ---- 편집 */
  // 확정/취소로 편집을 끝내는 중인지. 끝낼 때 focusGrid() 가 입력창의 blur 를 일으키는데,
  // 그 blur 가 다시 commitEdit 을 부르면 Escape 취소가 확정으로 바뀌거나 Enter 가 두 번 확정된다.
  const editClosing = useRef(false);

  const startEdit = (row: number, col: number) => {
    if (!editable || deletedRows.has(row)) return; // 편집 불가 결과 / 삭제 예정 행
    const cell = effectiveCell(row, col);
    editClosing.current = false;
    setEditing({ row, col });
    setEditValue(rawOf(cell) === null ? '' : textOf(cell));
  };

  const commitEdit = () => {
    if (!editing || editClosing.current) return;
    editClosing.current = true;
    const { row, col } = editing;
    setEditing(null);
    focusGrid();
    applyText(row, col, editValue);
  };

  // 입력 문자열을 셀 값으로 반영한다 (편집 확정, 붙여넣기). 반영한 값을 돌려준다
  const applyText = (row: number, col: number, text: string): DataValue => {
    const current = effectiveCell(row, col);
    if (isNewRow(row)) {
      const next = parseEdited(text, typeHint(columns[col].data_type));
      if (!valuesEqual(next, current)) onNewRowChange(row - rows.length, col, next);
      return next;
    }
    const original = rows[row].values[col];
    const next = parseEdited(text, original);
    // 값이 바뀌지 않았으면 변경으로 취급하지 않는다
    if (!valuesEqual(next, current)) onCellChange(row, columns[col].name, original, next);
    return next;
  };

  /* ---- 붙여넣기 (TSV) */
  // 선택 셀(영역이면 왼쪽 위)부터 클립보드의 행 × 열을 채운다. 값이 하나뿐이고 영역이 있으면 영역 전체를 채운다.
  // 화면에 있는 행·컬럼까지만 채우고(필터로 숨은 행은 건너뜀), 삭제 예정 행은 건너뛴다. 빈 값은 NULL.
  const pasteTsv = (text: string) => {
    if (!editable || !active) return;
    const grid = parseTsv(text);
    const single = grid.length === 1 && grid[0].length === 1;
    const top = range ? range.top : view.indexOf(active.row);
    const left = range ? range.left : active.col;
    if (top < 0) return;
    const height = single && range ? range.bottom - range.top + 1 : grid.length;
    const width = single && range ? range.right - range.left + 1 : Math.max(...grid.map((r) => r.length));
    const bottom = Math.min(view.length - 1, top + height - 1);
    const right = Math.min(columns.length - 1, left + width - 1);

    const pasted = new Map<string, DataValue>();
    for (let p = top; p <= bottom; p++) {
      const row = view[p];
      if (deletedRows.has(row)) continue;
      for (let c = left; c <= right; c++) {
        const s = single ? grid[0][0] : grid[p - top][c - left];
        if (s === undefined) continue; // 짧은 행: 남는 컬럼은 그대로 둔다
        pasted.set(`${row}_${c}`, applyText(row, c, s));
      }
    }

    // 붙여넣은 영역을 선택하고, 선택 셀 값(우측 패널)을 붙여넣은 값으로 다시 알린다
    const end = { row: view[bottom], col: right };
    setAnchor(bottom === top && right === left ? null : { row: view[top], col: left });
    setActive(end);
    const valueAt = (c: number) => pasted.get(`${end.row}_${c}`) ?? effectiveCell(end.row, c);
    const record: RecordField[] = columns.map((c, i) => ({ name: c.name, value: valueAt(i) }));
    onSelectCell(columns[end.col].name, valueAt(end.col), record, true);
  };

  const cancelEdit = () => {
    editClosing.current = true;
    setEditing(null);
    focusGrid();
  };

  /* ---- 셀/행 우클릭 메뉴 */
  // 탭 구분 텍스트 (Excel 붙여넣기 형식). 탭·줄바꿈·따옴표가 있는 값은 따옴표로 감싼다
  const tsvField = (v: DataValue) => {
    const s = textOf(v);
    return /[\t\r\n"]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
  };
  const copyText = (s: string) => navigator.clipboard?.writeText(s);
  // IN 조건절 값 목록. target 이 없으면 셀 영역(화면 순서), 있으면 그 행들의 한 컬럼
  const inListOf = (target: { rows: number[]; col: number } | null): string => {
    const cols = target ? [target.col] : range ? Array.from({ length: range.right - range.left + 1 }, (_, k) => range.left + k) : [];
    const rowIds = target ? target.rows : range ? view.slice(range.top, range.bottom + 1) : [];
    return toSqlInList(
      rowIds.map((r) => cols.map((c) => effectiveCell(r, c))),
      dbKind,
      cols.map((c) => columns[c].raw_type_name ?? ''),
    );
  };
  // 셀 영역을 TSV 로 (화면의 행 순서, 적용 전 수정값 반영)
  const rangeTsv = () =>
    range
      ? view
          .slice(range.top, range.bottom + 1)
          .map((r) => {
            const cells: string[] = [];
            for (let c = range.left; c <= range.right; c++) cells.push(tsvField(effectiveCell(r, c)));
            return cells.join('\t');
          })
          .join('\n')
      : '';

  const openCellMenu = (e: React.MouseEvent, row: number, col: number) => {
    if (editing) return; // 편집 입력칸에서는 브라우저 메뉴(복사/붙여넣기)를 그대로 쓴다
    e.preventDefault();
    // 비교용으로 고른 행 위에서 열면 그 선택을 유지하고, 아니면 이 행만 대상으로 한다
    const keepPicked = picked.has(row);
    if (!keepPicked && picked.size) setPicked(new Set());
    // 셀 영역 안에서 열면 영역을 유지한다
    const keepRange = inRange(row, col);
    if (!keepRange) select(row, col);
    focusGrid();

    const targetRows = keepPicked ? pickedInOrder() : [row];
    const colName = columns[col].name;
    const value = effectiveCell(row, col);
    const isNull = rawOf(value) === null;
    // 복사 대상: 셀 영역 안에서 열었으면 그 영역, 아니면 우클릭한 셀 (화면의 행 순서, 적용 전 수정값 반영)
    const sel = keepRange && range ? range : { top: view.indexOf(row), bottom: view.indexOf(row), left: col, right: col };
    const selectionTsv = (header: boolean) => {
      const cols: number[] = [];
      for (let c = sel.left; c <= sel.right; c++) cols.push(c);
      return [
        ...(header ? [cols.map((c) => tsvField({ type: 'Text', value: columns[c].name })).join('\t')] : []),
        ...view.slice(sel.top, sel.bottom + 1).map((r) => cols.map((c) => tsvField(effectiveCell(r, c))).join('\t')),
      ].join('\n');
    };
    const setColFilter = (f: FilterSpec) => setFilters((prev) => ({ ...prev, [col]: f }));
    // SQL 문 복사: 선택 행들, 셀 영역이면 영역의 컬럼만 (MERGE 는 키 컬럼을 더한다), 아니면 모든 컬럼
    const dmlTarget = {
      kind: dbKind,
      table: tableName,
      schema: tableSchema,
      columns: columns.map((c) => ({ name: c.name, rawType: c.raw_type_name })),
      keyCols: keyColumnsOf(columns, primaryKeys),
    };
    const dmlCols = keepRange && range ? columns.map((_c, i) => i).filter((i) => i >= sel.left && i <= sel.right) : columns.map((_c, i) => i);
    const dmlRows = () => view.slice(sel.top, sel.bottom + 1).map((r) => columns.map((_c, i) => effectiveCell(r, i)));
    const dmlItem = (dml: DmlKind, label: string): MenuItem => ({
      label,
      disabled: !!dmlUnavailable(dml, dmlTarget, dmlCols),
      onSelect: () => copyText(generateDml(dml, dmlTarget, dmlRows(), dmlCols)),
    });

    const items: MenuItem[] = [
      // 복사 / 복사 (헤더 포함): 선택된 셀 기준 TSV (Excel 붙여넣기 형식)
      { label: t('ctx.copy'), icon: Copy, shortcut: 'Ctrl+C', onSelect: () => copyText(selectionTsv(false)) },
      { label: t('ctx.copyHeader'), onSelect: () => copyText(selectionTsv(true)) },
      { label: t('ctx.copyValue'), onSelect: () => copyText(textOf(value)) },
      dmlItem('insert', t('ctx.copyInsert')),
      dmlItem('update', t('ctx.copyUpdate')),
      dmlItem('merge', t('ctx.copyMerge')),
      {
        // 영역이면 영역의 값, 아니면 대상 행들의 이 컬럼 값
        label: t('ctx.copyInList'),
        onSelect: () => copyText(inListOf(keepRange && range ? null : { rows: targetRows, col })),
      },
      {
        // 선택된 셀 기준: 여러 컬럼에 걸친 영역이면 그 컬럼명들을 쉼표로 이어서 (SELECT/INSERT 컬럼 목록에 바로 쓰도록)
        label: t('grid.copyName'),
        onSelect: () => copyText(columns.slice(sel.left, sel.right + 1).map((c) => c.name).join(', ')),
      },
      'separator',
      {
        label: t('grid.compareTitle'),
        icon: GitCompareArrows,
        disabled: !keepPicked || picked.size < 2 || picked.size > MAX_COMPARE,
        onSelect: openCompare,
      },
      'separator',
      // 필터는 원본 값 기준이므로 추가 예정 행에서는 쓰지 않는다
      {
        label: isNull ? t('ctx.filterIsNull') : t('ctx.filterEquals', { v: textOf(value).slice(0, 30) }),
        icon: Filter,
        disabled: isNewRow(row),
        onSelect: () => setColFilter(isNull ? { op: 'isNull', value: '' } : { op: 'equals', value: textOf(value) }),
      },
      {
        label: isNull ? t('ctx.filterNotNull') : t('ctx.filterNotEquals', { v: textOf(value).slice(0, 30) }),
        disabled: isNewRow(row),
        onSelect: () => setColFilter(isNull ? { op: 'notNull', value: '' } : { op: 'notEquals', value: textOf(value) }),
      },
      { label: t('grid.clearFilter'), disabled: !filters[col], onSelect: () => setFilters((prev) => {
        const next = { ...prev };
        delete next[col];
        return next;
      }) },
    ];
    if (onAddRow && onDeleteRow && onRevert) {
      const deleted = deletedRows.has(row);
      // 셀 영역 안에서 열면 영역에 걸친 행 모두가 대상
      const delRows = keepRange ? selectedRows : [row];
      const multi = delRows.length > 1;
      const allDeleted = delRows.every((r) => isNewRow(r) || deletedRows.has(r)) && delRows.some((r) => !isNewRow(r));
      items.push(
        'separator',
        { label: t('ctx.editCell'), icon: Pencil, shortcut: 'F2', disabled: !editable || deleted, onSelect: () => startEdit(row, col) },
        { label: t('bottom.addRow'), icon: Plus, disabled: !editable, onSelect: onAddRow },
        {
          label: multi
            ? allDeleted ? t('ctx.undeleteRows', { n: delRows.length }) : t('ctx.deleteRows', { n: delRows.length })
            : isNewRow(row) ? t('ctx.removeNewRow') : deleted ? t('ctx.undeleteRow') : t('ctx.deleteRow'),
          icon: Trash2,
          danger: multi ? !allDeleted : !deleted,
          disabled: !editable,
          onSelect: () => onDeleteRow(delRows),
        },
        { label: t('bottom.revert'), icon: RotateCcw, disabled: pendingCount === 0, onSelect: onRevert },
      );
    }
    setCellMenu({ x: e.clientX, y: e.clientY, title: `${colName} · ${isNewRow(row) ? '+' : `#${view.indexOf(row) + 1}`}`, items });
  };

  /* ---- 키보드 */
  // 선택 셀들(영역이면 영역, 아니면 선택 셀)에 NULL 을 넣는다. 삭제 예정 행은 건너뛴다
  const setSelectionNull = () => {
    if (!editable || !active) return;
    const top = range ? range.top : view.indexOf(active.row);
    const bottom = range ? range.bottom : top;
    const left = range ? range.left : active.col;
    const right = range ? range.right : active.col;
    if (top < 0) return;
    for (let p = top; p <= bottom; p++) {
      const row = view[p];
      if (deletedRows.has(row)) continue;
      for (let c = left; c <= right; c++) applyText(row, c, '');
    }
    // 선택 셀 값(우측 패널)을 NULL 로 다시 알린다
    const record: RecordField[] = columns.map((c, i) => ({
      name: c.name,
      value: i >= left && i <= right && !deletedRows.has(active.row) ? NULL_VALUE : effectiveCell(active.row, i),
    }));
    onSelectCell(columns[active.col].name, record[active.col].value, record, true);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (editing) return;

    // Ctrl+Alt+N: 선택 셀에 NULL 입력. 전역 단축키(새 콘솔 탭)보다 먼저 처리하고 전달을 막는다
    if (e.ctrlKey && e.altKey && !e.shiftKey && e.code === 'KeyN') {
      e.preventDefault();
      e.stopPropagation();
      setSelectionNull();
      return;
    }

    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'o') {
      e.preventDefault(); // 브라우저의 "파일 열기" 방지
      if (columns.length) setGotoOpen(true);
      return;
    }
    if (!columns.length || !view.length) return;

    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'c' && active) {
      e.preventDefault();
      // 영역이면 TSV, 한 셀이면 값 그대로
      copyText(range ? rangeTsv() : textOf(effectiveCell(active.row, active.col)));
      return;
    }

    // Ctrl+A: 모든 셀을 영역으로 선택. 고정 모서리를 오른쪽 아래에 두고 선택 셀은 왼쪽 위(화면도 그쪽으로)
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      setAnchor({ row: view[view.length - 1], col: columns.length - 1 });
      select(view[0], 0, true);
      return;
    }

    // Shift+Space: 선택 행(셀 영역이면 걸친 행 모두)의 모든 컬럼을 영역으로 선택.
    // 선택 셀은 그대로 두고(화면도 움직이지 않음), 고정 모서리를 반대쪽 끝 행에 두어 행 단위 영역으로 표시한다
    const isSpace = e.code === 'Space' || e.key === ' ';
    if (isSpace && e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey && active) {
      e.preventDefault();
      const pos = view.indexOf(active.row);
      if (pos < 0) return;
      const otherEnd = range ? (range.top === pos ? range.bottom : range.top) : pos;
      setAnchor({ row: view[otherEnd], col: active.col, fullRows: true });
      return;
    }

    // Ctrl+Shift+I: 선택 컬럼(셀 영역이면 걸친 컬럼 모두)의 모든 행을 영역으로 선택 (컬럼 모드 선택)
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && (e.code === 'KeyI' || e.key.toLowerCase() === 'i') && active) {
      e.preventDefault();
      e.stopPropagation();
      const otherCol = range ? (range.left === active.col ? range.right : range.left) : active.col;
      setAnchor({ row: view[view.length - 1], col: otherCol });
      select(view[0], active.col, true);
      return;
    }

    // Ctrl+Y: 선택 행(셀 영역이면 걸친 행 모두)을 삭제 대상으로 표시 (툴바의 행 삭제 버튼과 같은 동작)
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'y') {
      e.preventDefault(); // 브라우저 다시 실행(Redo) 방지
      if (editable && onDeleteRow && selectedRows.length) onDeleteRow(selectedRows);
      return;
    }

    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'd') {
      e.preventDefault(); // 브라우저 북마크 방지
      openCompare();
      return;
    }
    if (e.key === 'Escape' && (picked.size > 0 || anchor)) {
      e.preventDefault();
      setPicked(new Set());
      setAnchor(null);
      return;
    }

    let pos = active ? view.indexOf(active.row) : -1;
    let col = active?.col ?? 0;
    const lastRow = view.length - 1;
    const lastCol = columns.length - 1;

    switch (e.key) {
      case 'ArrowDown':
        if (hasMore && pos >= lastRow) onFetchMore(); // 마지막 행에서 아래로 가면 다음 청크
        pos = pos < 0 ? 0 : Math.min(lastRow, pos + 1);
        break;
      case 'ArrowUp': pos = pos < 0 ? 0 : Math.max(0, pos - 1); break;
      case 'ArrowRight': col = Math.min(lastCol, col + 1); pos = Math.max(pos, 0); break;
      case 'ArrowLeft': col = Math.max(0, col - 1); pos = Math.max(pos, 0); break;
      case 'PageDown':
        if (hasMore && pos + PAGE_STEP >= lastRow) onFetchMore();
        pos = Math.min(lastRow, Math.max(pos, 0) + PAGE_STEP);
        break;
      case 'PageUp': pos = Math.max(0, Math.max(pos, 0) - PAGE_STEP); break;
      case 'Home':
        col = 0;
        pos = e.ctrlKey ? 0 : Math.max(pos, 0);
        break;
      case 'End':
        col = lastCol;
        pos = e.ctrlKey ? lastRow : Math.max(pos, 0);
        break;
      case 'Tab':
        pos = Math.max(pos, 0);
        if (e.shiftKey) {
          if (col > 0) col--;
          else if (pos > 0) { pos--; col = lastCol; }
        } else if (col < lastCol) col++;
        else if (pos < lastRow) { pos++; col = 0; }
        break;
      case 'Enter':
      case 'F2':
        if (active) {
          e.preventDefault();
          startEdit(active.row, active.col);
        }
        return;
      default:
        return;
    }
    e.preventDefault();
    // Shift+방향키/PageUp/PageDown/Home/End: 셀 영역을 넓힌다 (Shift+Tab 은 이전 셀로 이동)
    select(view[pos], col, e.shiftKey && e.key !== 'Tab');
  };

  /* ---- 정렬 */
  const toggleSort = (col: number, additive: boolean) => {
    setSorts((prev) => {
      const cur = prev.find((s) => s.col === col);
      const next: SortSpec | null = !cur ? { col, dir: 'asc' } : cur.dir === 'asc' ? { col, dir: 'desc' } : null;
      if (additive) {
        const others = prev.filter((s) => s.col !== col);
        return next ? [...others, next] : others;
      }
      return next ? [next] : [];
    });
  };

  const setSort = (col: number, dir: SortDir | null) =>
    setSorts((prev) => {
      const others = prev.filter((s) => s.col !== col);
      return dir ? (prev.length > 1 ? [...others, { col, dir }] : [{ col, dir }]) : others;
    });

  /* ---- 컬럼 크기 */
  const widthOf = (i: number) => widths[i] ?? DEFAULT_WIDTH;

  const startResize = (e: React.PointerEvent, col: number) => {
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startW = widthOf(col);
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
    const move = (ev: PointerEvent) =>
      setWidths((w) => ({ ...w, [col]: Math.max(MIN_WIDTH, startW + ev.clientX - startX) }));
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      document.body.style.cursor = '';
      document.body.style.userSelect = '';
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  // 그리드와 같은 글꼴로 문자열의 실제 픽셀 너비를 잰다 (한글 등 폭이 다른 문자도 정확히)
  const measureCtx = useRef<CanvasRenderingContext2D | null>(null);
  const textWidth = (text: string, font: string): number => {
    measureCtx.current ??= document.createElement('canvas').getContext('2d');
    const ctx = measureCtx.current;
    if (!ctx) return text.length * 7;
    ctx.font = font;
    return ctx.measureText(text).width;
  };

  // 너비 자동 맞춤: 컬럼명(+키/정렬/필터 아이콘, 메뉴 버튼)과 앞 200행 값 중 넓은 쪽.
  // 데이터 유형은 계산에 넣지 않는다 (남는 공간에만 표시되는 보조 정보).
  const autosize = (col: number) => {
    const c = columns[col];
    const table = containerRef.current?.querySelector('table');
    const family = table ? getComputedStyle(table).fontFamily : 'monospace';

    let header = textWidth(c.name + (isKey(c.name, c.is_primary_key) ? ' 🔑' : ''), `600 11px ${family}`);
    const sortIdx = sorts.findIndex((s) => s.col === col);
    if (sortIdx >= 0) header += 16 + (sorts.length > 1 ? 4 + textWidth(String(sortIdx + 1), `9px ${family}`) : 0); // 화살표(12) + 간격
    if (filters[col]) header += 16; // 필터 아이콘(12) + 간격
    header += 12 + 12 + 18 + 1 + 4; // th 좌우 여백, 크기 조절 손잡이 자리(pr-3), 메뉴 버튼, 테두리, 여유

    const dataFont = `11px ${family}`;
    const data = rows.slice(0, 200).reduce((m, r) => Math.max(m, textWidth(textOf(r.values[col]), dataFont)), 0) + 12 + 1 + 4;

    setWidths((w) => ({ ...w, [col]: Math.min(600, Math.max(MIN_WIDTH, Math.ceil(Math.max(header, data)))) }));
  };

  /* ---- 가상 스크롤 */
  const hasGrid = !!data && columns.length > 0;
  /** 한 화면에 보이는 행 수 = 그리기 블록 크기이자 위/아래 버퍼 크기 */
  const pageRows = Math.max(OVERSCAN, Math.ceil(viewportHeight / rowHeight));
  const blockOf = (row: number) => Math.floor(row / pageRows) * pageRows;

  // 가로 가상 스크롤: 컬럼 왼쪽 위치(표 기준 px). offs[i] = i 번째 컬럼의 왼쪽, offs[n] = 표 전체 너비
  const colOffsets = useMemo(() => {
    const offs = [ROWNUM_WIDTH];
    for (let i = 0; i < columns.length; i++) offs.push(offs[i] + (widths[i] ?? DEFAULT_WIDTH));
    return offs;
  }, [columns, widths]);
  /** 가로 블록 = 한 화면 너비 (그리기 단위이자 좌/우 버퍼 크기) */
  const pageWidth = Math.max(200, viewportWidth);
  const colBlockOf = (x: number) => Math.floor(x / pageWidth) * pageWidth;
  // 그릴 컬럼 구간 [c0, c1): 기준 블록에서 왼쪽 한 화면, 오른쪽 세 화면 (실제 화면은 [기준, 기준 + 2화면) 안)
  let c0 = 0;
  let c1 = columns.length;
  {
    const x0 = colBase - pageWidth;
    const x1 = colBase + pageWidth * 3;
    while (c0 < columns.length && colOffsets[c0 + 1] <= x0) c0++;
    c1 = c0;
    while (c1 < columns.length && colOffsets[c1] < x1) c1++;
    // 편집 중인 컬럼은 구간 밖으로 스크롤돼도 그린다 (입력창이 사라지지 않게)
    if (editing) {
      c0 = Math.min(c0, editing.col);
      c1 = Math.max(c1, editing.col + 1);
    }
  }
  const visibleCols = useMemo(() => Array.from({ length: Math.max(0, c1 - c0) }, (_, k) => c0 + k), [c0, c1]);
  const leftPad = colOffsets[c0] - ROWNUM_WIDTH;
  const rightPad = colOffsets[columns.length] - colOffsets[c1];

  // 새 결과(새 SQL 실행)를 받으면 스크롤을 맨 위/왼쪽으로 되돌린다. 화면을 그리기 전에 처리한다.
  // 더 불러오기(같은 columns 객체에 기존 행 객체를 그대로 두고 행만 붙임)와 탭 전환(stateKey 변경)은 위치를 유지한다.
  const scrollData = useRef(data);
  const scrollKey = useRef(stateKey);
  useLayoutEffect(() => {
    const prev = scrollData.current;
    const sameTab = scrollKey.current === stateKey;
    scrollData.current = data;
    scrollKey.current = stateKey;
    if (!data || prev === data || !sameTab) return;
    const appended = !!prev && prev.columns === data.columns && (prev.rows.length === 0 || prev.rows[0] === data.rows[0]);
    if (appended) return;
    const el = containerRef.current;
    if (el) {
      el.scrollTop = 0;
      el.scrollLeft = 0;
    }
    setFirstRow(0);
    setColBase(0);
  }, [data, stateKey]);

  // 보이는 영역 크기 추적 (패널 크기 조절 등)
  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!hasGrid || !el) return;
    const update = () => {
      setViewportHeight(el.clientHeight);
      setViewportWidth(el.clientWidth);
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [hasGrid]);

  // 행 수/행 높이가 바뀌면(필터, 새 결과) 브라우저가 보정한 scrollTop 에 맞춰 구간을 다시 잡는다
  useLayoutEffect(() => {
    const el = containerRef.current;
    if (el) setFirstRow(blockOf(Math.floor(el.scrollTop / rowHeight)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hasGrid, view.length, rowHeight, viewportHeight]);

  // 컬럼 구성/너비/화면 너비가 바뀌면(새 결과, 크기 조절) 브라우저가 보정한 scrollLeft 에 맞춰 가로 구간을 다시 잡는다
  useLayoutEffect(() => {
    const el = containerRef.current;
    if (el) setColBase(colBlockOf(el.scrollLeft));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hasGrid, colOffsets, pageWidth]);

  // 실제 행 높이 측정. 편집 중인 행(입력창 때문에 높음)과 구간의 첫 행(border-collapse 로 반 픽셀 작음)은 제외.
  // 측정은 강제 레이아웃을 일으키므로 매 렌더(스크롤)마다 하지 않고 결과/컬럼이 바뀔 때만 한다.
  useLayoutEffect(() => {
    const trs = containerRef.current?.querySelectorAll<HTMLElement>('tbody tr[data-row]:not([data-editing])');
    if (!trs || trs.length === 0) return;
    const tr = trs[trs.length > 1 ? 1 : 0];
    const h = tr.getBoundingClientRect().height;
    if (h > 0 && Math.abs(h - rowHeight) > 0.25) setRowHeight(h);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data, columns, rows.length > 0]);

  useLayoutEffect(() => {
    const h = headRef.current?.getBoundingClientRect().height ?? 0;
    if (h > 0 && Math.ceil(h) !== headHeight) setHeadHeight(Math.ceil(h));
  });

  // 행 컴포넌트가 부르는 동작: ref 를 매 렌더 최신 함수로 갱신 (행 props 는 그대로 → 행을 다시 그리지 않음)
  const rowHandlers = useRef<RowHandlers>(null as unknown as RowHandlers);
  rowHandlers.current = {
    pickByClick,
    select,
    cellMouseDown,
    activeCol: () => active?.col ?? 0,
    startEdit,
    openCellMenu,
    setEditValue,
    commitEdit,
    cancelEdit,
  };
  const pickHint = t('grid.pickHint');

  /* ---- 렌더 */
  if (!data || columns.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center h-full text-jb-muted text-xs">
        <AlertCircle className="w-6 h-6 mb-1.5 opacity-40" />
        <span>{t('bottom.empty')}</span>
      </div>
    );
  }

  const totalWidth = ROWNUM_WIDTH + columns.reduce((sum, _c, i) => sum + widthOf(i), 0);
  const isFiltered = filteredView.length !== rows.length;

  // 그릴 구간 [start, end) 과 위/아래 빈 공간 높이.
  // first 는 블록 시작 행이므로 실제 화면은 [first, first + 블록 + 한 화면) 안에 있다. 그 위/아래로 한 화면씩 더 그린다.
  const rangeOf = (first: number) => {
    const s = Math.max(0, Math.min(first, view.length) - pageRows);
    const e = Math.min(view.length, first + pageRows * 3);
    return [s, Math.max(s, e)] as const;
  };
  const [start, end] = rangeOf(firstRow);
  // 실제로 그릴 행 위치(view 내 index, 오름차순). 편집 중인 행은 구간 밖으로 스크롤돼도 항상 그려서
  // 입력창(포커스, 입력 중인 값)이 사라지지 않게 한다. 사이의 빈 구간은 spacer 행으로 채운다.
  const editPos = editing ? view.indexOf(editing.row) : -1;
  const positions: number[] = [];
  if (editPos >= 0 && editPos < start) positions.push(editPos);
  for (let p = start; p < end; p++) positions.push(p);
  if (editPos >= end) positions.push(editPos);
  const lastPos = positions.length ? positions[positions.length - 1] : -1;
  const bottomPad = (view.length - lastPos - 1) * rowHeight;
  // 실제로 그리는 칸 수: 행 번호 + 왼쪽 빈 칸 + 보이는 컬럼 + 오른쪽 빈 칸
  const renderedColCount = 1 + (leftPad > 0 ? 1 : 0) + visibleCols.length + (rightPad > 0 ? 1 : 0);
  const spacer = (rows: number) => (
    <tr aria-hidden="true">
      <td colSpan={renderedColCount} style={{ height: rows * rowHeight, padding: 0, border: 0 }} />
    </tr>
  );

  return (
    <div className="relative flex flex-col h-full min-h-0">
      {notice && (
        <div className="shrink-0 px-2 py-0.5 text-[10px] text-jb-warn border-b border-jb-border bg-jb-panel">{notice}</div>
      )}
      <div
        ref={containerRef}
        tabIndex={0}
        // 전역 단축키보다 그리드 동작이 우선하는 키 (app/hooks.ts useGlobalShortcuts)
        data-local-keys="Ctrl+Alt+N Shift+Space Ctrl+Y Ctrl+D Ctrl+A Ctrl+C Ctrl+O"
        onKeyDown={onKeyDown}
        onPaste={(e) => {
          if (editing) return; // 편집 입력창의 붙여넣기는 그대로
          const text = e.clipboardData.getData('text/plain');
          if (!text || !active) return;
          e.preventDefault();
          pasteTsv(text);
        }}
        onMouseOver={(e) => {
          // 드래그 중이면 영역을 마우스 아래 셀까지 넓힌다
          if (dragging.current) {
            const td = (e.target as HTMLElement).closest<HTMLElement>('td[data-cell]');
            const [r, c] = (td?.dataset.cell ?? '').split('_').map(Number);
            if (td && (r !== active?.row || c !== active?.col)) select(r, c, true);
          }
          const span = e.target as HTMLElement;
          if (span.tagName === 'SPAN' && !span.title && span.parentElement?.dataset.cell) span.title = span.textContent ?? '';
        }}
        className="flex-1 overflow-auto bg-jb-bg outline-none focus:outline-none"
        // 선택 셀을 보이게 스크롤할 때 고정 헤더 아래로 들어가지 않게 (실제 헤더 높이, 측정 전에는 28)
        style={{ scrollPaddingTop: headHeight }}
        onScroll={(e) => {
          const el = e.currentTarget;
          // 블록이 바뀔 때만 상태가 바뀌어 다시 그린다 (같은 값이면 React 가 렌더를 건너뜀)
          setFirstRow(blockOf(Math.floor(el.scrollTop / rowHeight)));
          setColBase(colBlockOf(el.scrollLeft));
          // 아래쪽 끝까지 한 화면 정도 남으면 다음 청크를 붙인다 (미리 읽어 둔 버퍼가 있으면 바로 붙는다)
          if (hasMore && !fetching && el.scrollHeight - el.scrollTop - el.clientHeight < Math.max(120, el.clientHeight)) onFetchMore();
        }}
      >
        <table className="border-collapse text-[11px] font-mono text-left" style={{ tableLayout: 'fixed', width: totalWidth }}>
          <colgroup>
            <col style={{ width: ROWNUM_WIDTH }} />
            {leftPad > 0 && <col style={{ width: leftPad }} />}
            {visibleCols.map((i) => (
              <col key={i} style={{ width: widthOf(i) }} />
            ))}
            {rightPad > 0 && <col style={{ width: rightPad }} />}
          </colgroup>
          {/* 고정 헤더: thead 가 아니라 칸(th)마다 sticky + 불투명 배경 (grid-head-cell, index.css).
              thead 배경에 기대면 접힌 테두리 표에서 브라우저가 그 배경을 가끔 그리지 않아 값이 헤더 위로 비쳐 보인다 */}
          <thead ref={headRef} className="text-jb-muted">
            <tr>
              <th className="grid-head-cell p-1.5 border-r border-jb-border text-center text-[10px]">#</th>
              {leftPad > 0 && <th aria-hidden="true" className="grid-head-cell p-0" />}
              {visibleCols.map((i) => {
                const col = columns[i];
                const sortIdx = sorts.findIndex((s) => s.col === i);
                const sort = sorts[sortIdx];
                const filtered = !!filters[i];
                return (
                  <th
                    key={i}
                    onClick={(e) => toggleSort(i, e.shiftKey)}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      setMenu({ x: e.clientX, y: e.clientY, col: i });
                    }}
                    data-active={active?.col === i ? '' : undefined}
                    className="grid-head-cell p-1.5 border-r border-jb-border cursor-pointer"
                  >
                    {/* 너비가 모자라면 데이터 유형이 먼저 줄어들고(가려지고), 그래도 모자랄 때만 컬럼명이 잘린다.
                        컬럼명 묶음은 줄어들지 않되 데이터 유형 간격(4px)과 메뉴 버튼 자리(18px)를 남긴 너비까지만 차지하고,
                        데이터 유형은 basis 0 의 flex-1 이라 남은 공간만 쓴다. */}
                    <div className="flex items-center pr-3 overflow-hidden">
                      <span className="flex items-center space-x-1 min-w-0 shrink-0 max-w-[calc(100%-22px)]">
                        <span className={`font-semibold truncate min-w-0 ${isKey(col.name, col.is_primary_key) ? 'text-amber-400' : 'text-jb-text'}`}>
                          {col.name} {isKey(col.name, col.is_primary_key) && <span title={t('grid.keyColumn')}>🔑</span>}
                        </span>
                        {sort &&
                          (sort.dir === 'asc' ? (
                            <ArrowUp className="w-3 h-3 text-jb-accent shrink-0" />
                          ) : (
                            <ArrowDown className="w-3 h-3 text-jb-accent shrink-0" />
                          ))}
                        {sorts.length > 1 && sort && <span className="text-[9px] text-jb-accent shrink-0">{sortIdx + 1}</span>}
                        {filtered && <Filter className="w-3 h-3 text-jb-warn shrink-0" />}
                      </span>
                      <span
                        title={col.raw_type_name}
                        className="flex-1 basis-0 min-w-0 ml-1 text-right text-[9px] text-jb-muted font-normal truncate"
                      >
                        {col.raw_type_name}
                      </span>
                      <button
                        title={t('grid.menu')}
                        onClick={(e) => {
                          e.stopPropagation();
                          const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
                          setMenu({ x: r.left, y: r.bottom, col: i });
                        }}
                        className="shrink-0 ml-0.5 p-0.5 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-text"
                      >
                        <ChevronDown className="w-3 h-3" />
                      </button>
                    </div>
                    <div
                      onPointerDown={(e) => startResize(e, i)}
                      onDoubleClick={(e) => {
                        e.stopPropagation();
                        autosize(i);
                      }}
                      onClick={(e) => e.stopPropagation()}
                      title={t('grid.resizeHint')}
                      className="absolute top-0 right-0 h-full w-1.5 cursor-col-resize hover:bg-jb-accent/60"
                    />
                  </th>
                );
              })}
              {rightPad > 0 && <th aria-hidden="true" className="grid-head-cell p-0" />}
            </tr>
          </thead>
          <tbody>
            {positions.map((displayIdx, k) => {
              const rIdx = view[displayIdx];
              const gap = displayIdx - (k === 0 ? 0 : positions[k - 1] + 1); // 앞 행과의 사이(그리지 않는 행 수)
              const editCol = editing?.row === rIdx ? editing.col : null;
              const inSel = !!range && displayIdx >= range.top && displayIdx <= range.bottom;
              return (
                <React.Fragment key={rIdx}>
                  {gap > 0 && spacer(gap)}
                  <GridRow
                    rIdx={rIdx}
                    displayIdx={displayIdx}
                    values={rowValues(rIdx)}
                    columns={columns}
                    dirtyCells={dirtyCells}
                    isNew={isNewRow(rIdx)}
                    isDeleted={deletedRows.has(rIdx)}
                    isPicked={picked.has(rIdx)}
                    activeCol={active?.row === rIdx ? active.col : null}
                    editCol={editCol}
                    selFrom={inSel && range ? range.left : null}
                    selTo={inSel && range ? range.right : null}
                    editValue={editCol !== null ? editValue : ''}
                    pickHint={pickHint}
                    h={rowHandlers}
                    visibleCols={visibleCols}
                    leftPad={leftPad}
                    rightPad={rightPad}
                  />
                </React.Fragment>
              );
            })}
            {bottomPad > 0 && spacer(view.length - lastPos - 1)}
          </tbody>
        </table>
        {view.length === 0 && <div className="p-4 text-center text-jb-muted">{t('grid.noMatch')}</div>}
      </div>

      {hasMore && (
        <div className="shrink-0 flex items-center justify-between px-2 py-0.5 text-[10px] border-t border-jb-border bg-jb-panel text-jb-muted">
          <span className="flex items-center space-x-1">
            {fetching && <span className="inline-block w-2 h-2 rounded-full bg-jb-accent animate-pulse" />}
            <span>{fetching ? t('grid.fetching') : t('grid.loadedMore', { n: rows.length })}</span>
          </span>
          <span className="flex items-center space-x-1">
            <button
              onClick={onFetchMore}
              disabled={fetching}
              className="px-1.5 py-0.5 rounded border border-jb-border hover:text-jb-text hover:bg-jb-hover disabled:opacity-50"
            >
              {t('grid.fetchMore', { n: fetchSize > 0 ? fetchSize : rows.length })}
            </button>
            <button
              onClick={onFetchAll}
              disabled={fetching}
              className="px-1.5 py-0.5 rounded border border-jb-border hover:text-jb-text hover:bg-jb-hover disabled:opacity-50"
            >
              {t('grid.fetchAll')}
            </button>
          </span>
        </div>
      )}

      {isFiltered && (
        <div className="shrink-0 px-2 py-0.5 text-[10px] text-jb-warn border-t border-jb-border bg-jb-panel">
          {t('grid.filtered', { shown: filteredView.length, total: rows.length })}
        </div>
      )}

      {picked.size > 0 && (
        <div className="shrink-0 flex items-center justify-between px-2 py-0.5 text-[10px] border-t border-jb-border bg-jb-panel text-jb-muted">
          <span>
            {t('grid.picked', { n: picked.size })}
            {picked.size < 2 && <span className="ml-2">{t('grid.pickHint')}</span>}
            {picked.size > MAX_COMPARE && <span className="ml-2 text-jb-warn">{t('grid.compareTooMany', { n: MAX_COMPARE })}</span>}
          </span>
          <span className="flex items-center space-x-1">
            <button
              onClick={openCompare}
              disabled={picked.size < 2 || picked.size > MAX_COMPARE}
              title={t('grid.compareTitle')}
              className="flex items-center space-x-1 px-1.5 py-0.5 rounded border border-jb-border text-jb-text hover:bg-jb-hover disabled:opacity-50 disabled:hover:bg-transparent"
            >
              <GitCompareArrows className="w-3 h-3" />
              <span>{t('grid.compare')}</span>
            </button>
            <button
              onClick={() => {
                setPicked(new Set());
                focusGrid();
              }}
              title={t('grid.clearPick')}
              className="p-0.5 rounded hover:bg-jb-hover hover:text-jb-text"
            >
              <X className="w-3 h-3" />
            </button>
          </span>
        </div>
      )}

      {cellMenu && (
        <ContextMenu
          {...cellMenu}
          onClose={() => {
            setCellMenu(null);
            focusGrid();
          }}
        />
      )}

      {compare && (
        <RowCompareModal
          columns={columns.map((c) => ({ name: c.name, type: c.raw_type_name }))}
          records={compare}
          onClose={() => {
            setCompare(null);
            focusGrid();
          }}
        />
      )}

      {menu && (
        <ColumnMenu
          x={menu.x}
          y={menu.y}
          colName={columns[menu.col].name}
          sort={sorts.find((s) => s.col === menu.col)?.dir ?? null}
          filter={filters[menu.col] ?? null}
          onSort={(dir) => setSort(menu.col, dir)}
          onFilter={(f) =>
            setFilters((prev) => {
              const next = { ...prev };
              if (f) next[menu.col] = f;
              else delete next[menu.col];
              return next;
            })
          }
          onAutosize={() => autosize(menu.col)}
          onResetWidth={() =>
            setWidths((w) => {
              const next = { ...w };
              delete next[menu.col];
              return next;
            })
          }
          onClose={() => {
            setMenu(null);
            focusGrid();
          }}
        />
      )}

      {gotoOpen && (
        <GotoColumn
          columns={columns.map((c) => ({ name: c.name, type: c.raw_type_name }))}
          currentCol={active?.col ?? 0}
          onPick={(col) => {
            setGotoOpen(false);
            const row = active && view.includes(active.row) ? active.row : view[0];
            if (row !== undefined) select(row, col);
            focusGrid();
          }}
          onClose={() => {
            setGotoOpen(false);
            focusGrid();
          }}
        />
      )}
    </div>
  );
});

/* ------------------------------------------------------------------ 컬럼 헤더 컨텍스트 메뉴 */

interface ColumnMenuProps {
  x: number;
  y: number;
  colName: string;
  sort: SortDir | null;
  filter: FilterSpec | null;
  onSort: (dir: SortDir | null) => void;
  onFilter: (f: FilterSpec | null) => void;
  onAutosize: () => void;
  onResetWidth: () => void;
  onClose: () => void;
}

const ColumnMenu: React.FC<ColumnMenuProps> = ({
  x, y, colName, sort, filter, onSort, onFilter, onAutosize, onResetWidth, onClose,
}) => {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);
  const [op, setOp] = useState<FilterOp>(filter?.op ?? 'contains');
  const [value, setValue] = useState(filter?.value ?? '');
  const [pos, setPos] = useState({ left: x, top: y });

  // 화면 밖으로 나가지 않도록 보정
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos({
      left: Math.max(4, Math.min(x, window.innerWidth - r.width - 4)),
      top: Math.max(4, Math.min(y, window.innerHeight - r.height - 4)),
    });
  }, [x, y]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [onClose]);

  const needsValue = op !== 'isNull' && op !== 'notNull';
  const apply = () => {
    if (needsValue && value === '') onFilter(null);
    else onFilter({ op, value });
    onClose();
  };

  const item = 'w-full flex items-center space-x-2 px-3 py-1.5 text-left hover:bg-jb-hover disabled:opacity-40 disabled:hover:bg-transparent';

  return (
    <div
      ref={ref}
      style={{ left: pos.left, top: pos.top }}
      className="fixed z-50 w-60 bg-jb-panel border border-jb-border rounded shadow-2xl text-xs text-jb-text py-1 select-none"
    >
      <div className="px-3 py-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider truncate">{colName}</div>

      <button className={item} onClick={() => { onSort('asc'); onClose(); }}>
        <ArrowUp className="w-3.5 h-3.5" />
        <span className="flex-1">{t('grid.sortAsc')}</span>
        {sort === 'asc' && <span className="text-jb-accent">●</span>}
      </button>
      <button className={item} onClick={() => { onSort('desc'); onClose(); }}>
        <ArrowDown className="w-3.5 h-3.5" />
        <span className="flex-1">{t('grid.sortDesc')}</span>
        {sort === 'desc' && <span className="text-jb-accent">●</span>}
      </button>
      <button className={item} disabled={!sort} onClick={() => { onSort(null); onClose(); }}>
        <span className="w-3.5" />
        <span>{t('grid.clearSort')}</span>
      </button>

      <div className="my-1 border-t border-jb-border" />

      <div className="px-3 py-1 space-y-1.5">
        <div className="flex items-center space-x-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider">
          <Filter className="w-3 h-3" />
          <span>{t('grid.filter')}</span>
        </div>
        <select
          value={op}
          onChange={(e) => setOp(e.target.value as FilterOp)}
          className="w-full bg-jb-bg border border-jb-border rounded px-1.5 py-1 focus:outline-none focus:border-jb-accent"
        >
          {FILTER_OPS.map((o) => (
            <option key={o} value={o}>
              {t(`grid.op.${o}` as MessageKey)}
            </option>
          ))}
        </select>
        {needsValue && (
          <input
            autoFocus
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') apply();
            }}
            placeholder={t('grid.filterValue')}
            className="w-full bg-jb-bg border border-jb-border rounded px-1.5 py-1 font-mono focus:outline-none focus:border-jb-accent"
          />
        )}
        <div className="flex justify-between">
          <button
            disabled={!filter}
            onClick={() => { onFilter(null); onClose(); }}
            className="px-2 py-1 rounded border border-jb-border hover:bg-jb-hover disabled:opacity-40"
          >
            {t('grid.clearFilter')}
          </button>
          <button onClick={apply} className="px-3 py-1 rounded bg-jb-accent text-white font-semibold hover:opacity-90">
            {t('grid.apply')}
          </button>
        </div>
      </div>

      <div className="my-1 border-t border-jb-border" />

      <button className={item} onClick={() => { onAutosize(); onClose(); }}>
        <span className="w-3.5" />
        <span>{t('grid.autosize')}</span>
      </button>
      <button className={item} onClick={() => { onResetWidth(); onClose(); }}>
        <span className="w-3.5" />
        <span>{t('grid.resetWidth')}</span>
      </button>
      <button
        className={item}
        onClick={() => {
          navigator.clipboard?.writeText(colName);
          onClose();
        }}
      >
        <span className="w-3.5" />
        <span>{t('grid.copyName')}</span>
      </button>
    </div>
  );
};
