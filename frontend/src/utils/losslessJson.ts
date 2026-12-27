/**
 * 큰 정수를 잃지 않고 실행 응답을 읽는다.
 *
 * 서버는 BIGINT 를 JSON 숫자로 보내는데, JSON.parse 는 2^53 을 넘는 정수를 가까운 값으로 바꾼다
 * (9007199254740993 → 9007199254740992). 멀티 DB 비교에서 다른 값이 같아 보이지 않도록
 * 값이 바뀌는 숫자만 원래 표기를 DataValue.exact 에 함께 담는다.
 */
import type { DataValue, QueryResult } from '../types';
import { canonicalNumber } from './canonicalNumber';

/** 원래 표기를 잠시 담아 두는 문자열의 머리말 (사용자 영역 문자라 실제 값과 겹치지 않는다) */
const MARK = '\uE000#';

const QUOTE = 34;
const BACKSLASH = 92;
const isDigit = (c: number) => c >= 48 && c <= 57;
/** 숫자 토큰에 쓰는 문자: 0-9 + - . e E */
const isNumberChar = (c: number) => isDigit(c) || c === 43 || c === 45 || c === 46 || c === 69 || c === 101;

/** JSON 본문에서 JS 숫자로 바꾸면 값이 달라지는 숫자만 표시 문자열로 바꾼다. 없으면 null */
const markUnsafeNumbers = (text: string): string | null => {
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
    if (canonicalNumber(token) === canonicalNumber(String(Number(token)))) continue;
    out.push(text.slice(copied, start), `"${MARK}${token}"`);
    copied = i;
  }
  if (out.length === 0) return null;
  out.push(text.slice(copied));
  return out.join('');
};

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
    cell.exact = JSON.stringify(v).replace(new RegExp(`"${MARK}([^"]*)"`, 'g'), '$1');
    cell.value = restored;
  }
};

/** /api/query/execute 응답 본문을 읽는다. 큰 정수가 없으면 JSON.parse 와 같다 */
export const parseExecuteResponse = <T extends { outcomes?: { data?: QueryResult | null }[] }>(text: string): T => {
  const marked = markUnsafeNumbers(text);
  if (marked === null) return JSON.parse(text) as T;
  const body = JSON.parse(marked) as T;
  for (const o of body.outcomes ?? []) {
    for (const row of o.data?.rows ?? []) row.values.forEach(restoreCell);
  }
  return body;
};
