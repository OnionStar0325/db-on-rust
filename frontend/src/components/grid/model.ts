/** 결과 그리드의 모델: 정렬/필터 타입, 상수, 값 비교·필터·입력 해석 (ResultGrid.tsx 에서 분리) */
import type { DataValue } from '../../types';
import { compareNumberText } from '../../utils/canonicalNumber';
import { rawOf, textOf } from '../../utils/dataValue';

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

/** 변경 적용 키: Ctrl+Enter (macOS 는 ⌘↩). Shift/Alt 를 함께 누르면 아니다 */
export const isApplyKey = (e: { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean }): boolean =>
  e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
