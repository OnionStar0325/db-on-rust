/** 결과 그리드의 모델: 정렬/필터 타입, 상수, 값 비교·필터·입력 해석 (ResultGrid.tsx 에서 분리) */
import type { ColumnMeta, DataValue, DatabaseKind } from '../../types';
import { compareNumberText } from '../../utils/canonicalNumber';
import { parseEdited, rawOf, textOf } from '../../utils/dataValue';

export type SortDir = 'asc' | 'desc';
export type FilterOp = 'contains' | 'equals' | 'notEquals' | 'gt' | 'gte' | 'lt' | 'lte' | 'isNull' | 'notNull';

export interface SortSpec {
  col: number;
  dir: SortDir;
}
export interface FilterSpec {
  op: FilterOp;
  value: string;
}
export interface Cell {
  row: number; // 원본 rows 인덱스 (정렬/필터와 무관하게 안정적)
  col: number;
}

export const FILTER_OPS: FilterOp[] = ['contains', 'equals', 'notEquals', 'gt', 'gte', 'lt', 'lte', 'isNull', 'notNull'];
export const DEFAULT_WIDTH = 160;
export const MIN_WIDTH = 48;
export const PAGE_STEP = 10;
/** 행 번호(#) 컬럼 너비 */
export const ROWNUM_WIDTH = 44;
/** 실제 행 높이를 재기 전 사용하는 추정값 (px) */
export const DEFAULT_ROW_HEIGHT = 29;
/** 가상 스크롤: 화면 위/아래로 미리 그려 둘 행 수의 최소값 (실제로는 한 화면 분량과 비교해 큰 쪽) */
export const OVERSCAN = 20;
/** 한 번에 비교할 수 있는 최대 행 수 (팝업의 가로 칸 수) */
export const MAX_COMPARE = 50;

/* ------------------------------------------------------------------ 값 유틸 */

export const isNumeric = (s: string) => s.trim() !== '' && !Number.isNaN(Number(s));

/** null 은 방향과 무관하게 항상 마지막 */
export const compareCells = (a: DataValue, b: DataValue, dir: SortDir): number => {
  const x = rawOf(a);
  const y = rawOf(b);
  if (x === null && y === null) return 0;
  if (x === null) return 1;
  if (y === null) return -1;
  let r: number;
  if (typeof x === 'number' && typeof y === 'number') r = a.exact || b.exact ? compareNumberText(textOf(a), textOf(b)) : x - y;
  else r = textOf(a).localeCompare(textOf(b), undefined, { numeric: true, sensitivity: 'base' });
  return dir === 'asc' ? r : -r;
};

export const matchesFilter = (cell: DataValue, f: FilterSpec): boolean => {
  const isNull = rawOf(cell) === null;
  if (f.op === 'isNull') return isNull;
  if (f.op === 'notNull') return !isNull;
  if (isNull) return false;

  const text = textOf(cell);
  const v = f.value;
  if (f.op === 'contains') return text.toLowerCase().includes(v.toLowerCase());

  const bothNumeric = isNumeric(text) && isNumeric(v);
  const cmp = bothNumeric ? compareNumberText(text, v) : text.localeCompare(v, undefined, { sensitivity: 'base' });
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

/** 컬럼 메타의 data_type → 편집 입력 해석용 기준 값 */
export const typeHint = (dataType: string | Record<string, unknown>): DataValue => {
  const name = (typeof dataType === 'string' ? dataType : Object.keys(dataType)[0] ?? '').toLowerCase();
  if (/int|serial/.test(name)) return { type: 'Int', value: 0 };
  if (/float|double|decimal|numeric|real/.test(name)) return { type: 'Float', value: 0 };
  if (/bool/.test(name)) return { type: 'Bool', value: false };
  if (/json/.test(name)) return { type: 'Json', value: {} };
  if (/date|time/.test(name)) return { type: 'DateTime', value: '' };
  return { type: 'Text', value: '' };
};

export const NULL_VALUE: DataValue = { type: 'Null' };

/**
 * NULL 이던 셀에 입력한 글자를 해석할 기준 값: 원본 값에는 형식이 없으므로 컬럼의 형식을 본다.
 * 글자 컬럼이면 입력한 그대로(007), 숫자 컬럼이면 숫자. 형식을 알 수 없으면 NULL 을 돌려준다 (숫자처럼 보이면 숫자로).
 */
export const nullHint = ({ data_type, raw_type_name }: ColumnMeta, kind: DatabaseKind): DataValue => {
  // SQLite 는 모든 컬럼을 Text 로 알려 준다. 선언한 형식의 친화성(affinity) 규칙으로 글자 컬럼만 가려낸다
  if (kind === 'sqlite') return !/int/i.test(raw_type_name) && /char|clob|text/i.test(raw_type_name) ? { type: 'Text', value: '' } : NULL_VALUE;
  // SQL Server sql_variant 는 값마다 형식이 다르다
  if (typeof data_type !== 'string' || /variant/i.test(raw_type_name)) return NULL_VALUE;
  return typeHint(data_type);
};

/**
 * 셀에 입력한 글자를 해석할 기준 값. NULL 은 컬럼의 형식을 본다. 실수 컬럼의 NaN 과 무한대는 글자로 오므로 역시 컬럼의 형식을 본다
 * (그대로 두면 새로 입력한 숫자가 글자로 전달된다)
 */
export const editBase = (original: DataValue, column: ColumnMeta, kind: DatabaseKind): DataValue => {
  if (original.type === 'Null' || original.value === undefined || original.value === null) return nullHint(column, kind);
  return original.type === 'Text' && column.data_type === 'Float' && /^(NaN|-?Infinity)$/.test(original.value) ? { type: 'Float', value: 0 } : original;
};

/** SQLite 에서 숫자로 선언한 컬럼 (INTEGER, REAL, DECIMAL(10,2) …). INT 가 없고 CHAR, CLOB, TEXT 가 있으면 글자 컬럼이다 */
const sqliteNumeric = (declared: string): boolean =>
  /int/i.test(declared) || (/real|floa|doub|num|dec/i.test(declared) && !/char|clob|text/i.test(declared));

/**
 * 셀에 입력한 글자 → 셀 값 (base: 해석할 기준 값). SQLite 는 글자 'Infinity' 를 숫자 컬럼에도 글자로 저장하므로,
 * 숫자로 선언한 컬럼에서는 실수로 보낸다. 다른 DB 는 글자를 컬럼 형식으로 읽는다
 */
export const typedCell = (input: string, base: DataValue, column: ColumnMeta, kind: DatabaseKind): DataValue => {
  const text = input.trim();
  return kind === 'sqlite' && /^-?Infinity$/.test(text) && sqliteNumeric(column.raw_type_name) ? { type: 'Float', value: text } : parseEdited(input, base);
};

/** 변경 적용 키: Ctrl+Enter (macOS 는 ⌘↩). Shift/Alt 를 함께 누르면 아니다 */
export const isApplyKey = (e: { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean }): boolean =>
  e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
