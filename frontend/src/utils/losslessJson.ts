/**
 * 큰 숫자를 반올림하지 않고 JSON 을 읽고 쓴다.
 *
 * 서버는 BIGINT 를 JSON 숫자로 보내고 받는데 JSON.parse 는 2^53 을 넘는 정수를 가까운 값으로 바꾼다
 * (9007199254740993 → 9007199254740992). 키가 바뀌면 다른 행을 고칠 수 있으므로 값이 바뀌는 숫자는 원래 표기를 지킨다.
 *  - 셀 값은 DataValue.exact 에 원래 표기를 담는다 (parseResultResponse, restoreTextCells)
 *  - 셀이 아닌 JSON 값(JSON View, 내보내기)은 그 숫자만 ExactNumber 로 둔다 (parseExactJson, stringifyExact)
 *  - 요청 본문은 exact 를 숫자 그대로 쓴다 (stringifyRequest). 서버와 주고받는 형식은 바뀌지 않는다
 */
import type { ColumnMeta, DataValue, DatabaseKind, RowData } from '../types';
import { canonicalNumber } from './canonicalNumber';
import { mysqlFloat } from './sqlInList';

/** 원래 표기를 잠시 담아 두는 문자열의 머리말 (사용자 영역 문자 + 실행마다 다른 값이라 실제 값과 겹치지 않는다) */
const MARK = `\uE000${Math.random().toString(36).slice(2)}#`;
const MARKED = new RegExp(`"${MARK}([^"]*)"`, 'g');

/** JS 숫자로 옮기면 값이 바뀌는 숫자. JSON 으로 쓸 때는 stringifyExact 를 쓴다 */
export class ExactNumber {
  constructor(readonly text: string) {}
  toString() {
    return this.text;
  }
  toJSON() {
    return MARK + this.text;
  }
}

/** 긴 숫자가 있을 수 있는 본문인지 빠르게 거른다 (없으면 글자를 하나씩 읽지 않는다) */
const LONG_NUMBER = /(?:^|[\s:,[])-?\d[\d.eE+-]{14}/;

const QUOTE = 34;
const BACKSLASH = 92;
const isDigit = (c: number) => c >= 48 && c <= 57;
/** 숫자 토큰에 쓰는 문자: 0-9 + - . e E */
const isNumberChar = (c: number) => isDigit(c) || c === 43 || c === 45 || c === 46 || c === 69 || c === 101;

/** 숫자 표기를 JS 숫자로 바꿔도 값이 같은지 */
const isSafeNumber = (token: string): boolean => {
  const s = String(Number(token));
  return s === token || canonicalNumber(token) === canonicalNumber(s);
};

/** JSON 본문에서 JS 숫자로 바꾸면 값이 달라지는 숫자만 표시 문자열로 바꾼다. 없으면 null */
const markUnsafeNumbers = (text: string): string | null => {
  if (!LONG_NUMBER.test(text)) return null;
  const out: string[] = [];
  let copied = 0;
  let i = 0;
  while (i < text.length) {
    const c = text.charCodeAt(i);
    if (c === QUOTE) {
      // 문자열은 건너뛴다: 앞의 역슬래시가 짝수 개인 따옴표가 끝이다
      let end = i;
      for (;;) {
        end = text.indexOf('"', end + 1);
        if (end < 0) return null; // 잘린 JSON: JSON.parse 가 오류를 낸다
        let slashes = 0;
        while (text.charCodeAt(end - 1 - slashes) === BACKSLASH) slashes++;
        if (slashes % 2 === 0) break;
      }
      i = end + 1;
      continue;
    }
    if (c !== 45 && !isDigit(c)) {
      i++;
      continue;
    }
    const start = i;
    while (i < text.length && isNumberChar(text.charCodeAt(i))) i++;
    // 유효 숫자 15자리까지는 값이 바뀌지 않는다
    if (i - start <= 15) continue;
    const token = text.slice(start, i);
    if (isSafeNumber(token)) continue;
    out.push(text.slice(copied, start), `"${MARK}${token}"`);
    copied = i;
  }
  if (out.length === 0) return null;
  out.push(text.slice(copied));
  return out.join('');
};

/** 이 JSON 글자를 JSON.parse 로 읽으면 값이 바뀌는 숫자가 있는지 */
export const hasUnsafeNumber = (text: string): boolean => markUnsafeNumbers(text) !== null;

/** JSON.parse 와 같고, 값이 바뀔 숫자만 ExactNumber 로 둔다 */
export const parseExactJson = (text: string): unknown => {
  const marked = markUnsafeNumbers(text);
  if (marked === null) return JSON.parse(text);
  return JSON.parse(marked, (_k, v) => (typeof v === 'string' && v.startsWith(MARK) ? new ExactNumber(v.slice(MARK.length)) : v));
};

/** JSON.stringify 와 같고, ExactNumber 는 원래 표기의 숫자로 쓴다 */
export const stringifyExact = (v: unknown, indent?: number): string => {
  const text = JSON.stringify(v, null, indent);
  return text?.includes(MARK) ? text.replace(MARKED, '$1') : text;
};

/** JSON.stringify 는 -0 을 0 으로 쓴다 */
const NEGATIVE_ZERO = new ExactNumber('-0.0');

/** 셀 값을 JSON 으로 내보낼 값 (숫자·불리언·JSON 은 형식 유지, NULL 은 null) */
export const jsonOf = (c: DataValue): unknown => {
  if (c.type === 'Null' || c.value === undefined || c.value === null) return null;
  if (c.exact === undefined) return Object.is(c.value, -0) ? NEGATIVE_ZERO : c.value;
  return c.type === 'Json' ? parseExactJson(c.exact) : new ExactNumber(c.exact);
};

/* ------------------------------------------------------------------ 요청 */

const isI64 = (s: string) => /^-?\d+$/.test(s) && BigInt.asIntN(64, BigInt(s)) === BigInt(s);

/** 서버의 Int 는 64비트 정수다. 그보다 큰 정수, 긴 소수, 큰 숫자가 든 JSON 은 서버가 보낼 때와 같이 글자(Text)로 보낸다 */
const wireCell = ({ type, exact }: DataValue): DataValue =>
  type !== 'Json' && isI64(exact!) ? { type: 'Int', value: new ExactNumber(exact!) } : { type: 'Text', value: exact };

/**
 * 변경 내용으로 보낼 셀 값. MySQL BIT 는 따옴표로 감싼 숫자를 글자로 읽으므로 (b = '5' 는 53 이 된다), 64비트 정수보다 큰 값을
 * 글자 대신 부호 없는 정수(UInt)로 보낸다. MySQL FLOAT 는 `mysqlFloat` 의 값으로 보낸다. 다른 컬럼은 그대로 둔다.
 * key: 행을 찾는 조건에 쓰는 원래 값인지
 */
export const editCell = (cell: DataValue, column: ColumnMeta | undefined, kind: DatabaseKind, key = false): DataValue => {
  if (kind === 'mysql' && column?.raw_type_name === 'BIT' && cell.exact !== undefined && /^\d+$/.test(cell.exact) && !isI64(cell.exact) && BigInt(cell.exact) < 1n << 64n) {
    return { type: 'UInt', value: new ExactNumber(cell.exact) };
  }
  if (cell.type !== 'Float' && cell.type !== 'Int') return cell;
  const n = kind === 'mysql' && column?.raw_type_name === 'FLOAT' && typeof cell.value === 'number' ? mysqlFloat(cell.value, key) : cell.value;
  if (cell.type === 'Float' && cell.exact === undefined && Object.is(n, -0)) return { type: 'Float', value: NEGATIVE_ZERO };
  return n === cell.value ? cell : { type: 'Float', value: n };
};

const isExactCell = (v: unknown): v is DataValue => !!v && typeof v === 'object' && 'type' in v && typeof (v as DataValue).exact === 'string';

/** 요청 본문을 만든다. exact 가 있는 셀은 반올림하지 않은 값으로 쓴다 */
export const stringifyRequest = (body: unknown): string => {
  const text = JSON.stringify(body);
  // 문자열 안의 따옴표는 \" 로 쓰이므로 이 검사는 실제 키만 찾는다
  if (!text?.includes('"exact":')) return text?.includes(MARK) ? text.replace(MARKED, '$1') : text;
  return JSON.stringify(body, (_k, v) => (isExactCell(v) ? wireCell(v) : v)).replace(MARKED, '$1');
};

/* ------------------------------------------------------------------ 응답 */

/** 표시 문자열을 숫자로 되돌린다 (JSON 값 안쪽까지). 하나라도 있었으면 found.hit = true */
const unmark = (v: unknown, found: { hit: boolean }): unknown => {
  if (typeof v === 'string') {
    if (!v.startsWith(MARK)) return v;
    found.hit = true;
    return Number(v.slice(MARK.length));
  }
  if (Array.isArray(v)) return v.map((x) => unmark(x, found));
  if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, unmark(x, found)]));
  return v;
};

const restoreCell = (cell: DataValue) => {
  const v = cell.value;
  if (typeof v === 'string') {
    if (!v.startsWith(MARK)) return;
    cell.exact = v.slice(MARK.length);
    cell.value = Number(cell.exact);
  } else if (cell.type === 'Json' && v && typeof v === 'object') {
    const found = { hit: false };
    const restored = unmark(v, found);
    if (!found.hit) return;
    cell.exact = JSON.stringify(v).replace(MARKED, '$1');
    cell.value = restored;
  }
};

const JSON_NUMBER = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$/;
export const isJsonNumber = (s: string) => JSON_NUMBER.test(s);

/** 글자로 온 숫자·JSON 컬럼의 값 → 원래 표기를 지닌 숫자·JSON. 숫자나 JSON 이 아니면 (NaN, $1.00) 그대로 둔다 */
const typedText = (cell: DataValue, json: boolean): DataValue => {
  const exact: string = cell.value;
  if (!json) return isJsonNumber(exact) ? { type: /^-?\d+$/.test(exact) ? 'Int' : 'Float', value: Number(exact), exact } : cell;
  try {
    return { type: 'Json', value: JSON.parse(exact), exact };
  } catch {
    return cell;
  }
};

/**
 * 서버는 자기 숫자 형식(64비트 정수, 배정밀도)에 담지 못하는 값을 글자로 보낸다: BIGINT UNSIGNED 의 큰 값, 긴 DECIMAL·NUMBER,
 * 그런 숫자가 든 JSON. 숫자·JSON 컬럼이면 원래 형식으로 바꿔, 정렬·필터·SQL·내보내기가 다른 값과 똑같이 다루게 한다
 */
export const restoreTextCells = (columns: ColumnMeta[], rows: RowData[]): void => {
  const cols = columns.flatMap((c, i) =>
    c.data_type === 'Integer' || c.data_type === 'Float' ? [{ i, json: false }] : c.data_type === 'Json' ? [{ i, json: true }] : [],
  );
  if (cols.length === 0) return;
  for (const { values } of rows) {
    for (const { i, json } of cols) if (values[i]?.type === 'Text') values[i] = typedText(values[i], json);
  }
};

interface ResultBody {
  /** /api/query/execute */
  outcomes?: { data?: { columns?: ColumnMeta[]; rows: RowData[] } | null }[];
  /** /api/query/fetch */
  rows?: RowData[];
}

/** 서버가 쓰는 Int 셀의 긴 값. 문자열 안의 따옴표는 \" 로 쓰이므로 `"value":` 는 실제 키만 찾는다 */
const LONG_INT_CELL = /"value":(-?\d{16,})(?=})/g;

/** 결과 행이 든 응답 본문(실행, 더 가져오기)을 읽는다. 큰 숫자가 없으면 JSON.parse 와 같다 */
export const parseResultResponse = <T extends ResultBody>(text: string): T => {
  // JSON 셀이 없으면 값이 바뀔 수 있는 숫자는 Int 셀뿐이다 (Float 는 서버도 배정밀도): 글자를 하나씩 읽지 않고 exact 를 붙인다
  const hasJson = text.includes('"type":"Json"');
  const marked = hasJson
    ? markUnsafeNumbers(text)
    : text.replace(LONG_INT_CELL, (cell, digits: string) => (isSafeNumber(digits) ? cell : `${cell},"exact":"${digits}"`));
  const body = JSON.parse(marked ?? text) as T;
  const restore = (rows: RowData[] | undefined) => hasJson && marked !== null && rows?.forEach((r) => r.values.forEach(restoreCell));
  restore(body.rows);
  for (const o of body.outcomes ?? []) {
    if (!o.data) continue;
    restore(o.data.rows);
    restoreTextCells(o.data.columns ?? [], o.data.rows ?? []);
  }
  return body;
};
