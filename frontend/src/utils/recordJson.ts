import { DataValue, RecordField } from '../types';
import { ExactNumber, jsonOf, parseExactJson, stringifyExact } from './losslessJson';

export interface JsonLine {
  text: string;
  /** 클릭한 셀에 해당하는 줄인지 */
  selected: boolean;
  /** 이 줄이 속한 컬럼의 레코드 순서 (= 그리드 컬럼 위치). 여는/닫는 중괄호 줄은 없음 */
  field?: number;
}

/** JSON View 에서 줄을 눌렀을 때 그리드에 보내는 이벤트: 그 컬럼으로 이동 (detail: { col, name }) */
export const GRID_GOTO_COLUMN_EVENT = 'dbr:grid-goto-column';
export interface GridGotoColumnDetail {
  col: number;
  name: string;
}

/** 누른 줄의 컬럼으로 그리드를 옮길 이벤트 내용. 동기화가 꺼져 있거나 컬럼에 속하지 않는 줄(바깥 중괄호)이면 null */
export const gridGotoTarget = (line: JsonLine, record: RecordField[], sync: boolean): GridGotoColumnDetail | null =>
  sync && line.field !== undefined ? { col: line.field, name: record[line.field]?.name ?? '' } : null;

/** 셀 값을 JSON 값으로 변환 (JSON 컬럼/JSON 문자열은 객체로 풀어서 보여줌) */
export const toJsonValue = (v: DataValue): unknown => {
  if (v.type === 'Null' || v.value === undefined || v.value === null) return null;
  if (v.type === 'Json') return jsonOf(v);
  if (typeof v.value === 'string' && /^\s*[[{]/.test(v.value)) {
    try {
      return parseExactJson(v.value);
    } catch {
      /* 문자열 그대로 */
    }
  }
  return jsonOf(v);
};

/* ------------------------------------------------------------------ 검색 */

export interface JsonMatcher {
  /** 키 이름 또는 값 문자열이 검색 조건과 맞는지 */
  test: (s: string) => boolean;
  /** 화면 강조용 (g 플래그) */
  highlight: RegExp;
}

export interface MatcherResult {
  matcher: JsonMatcher | null;
  /** 정규식 문법 오류 메시지 */
  error: string | null;
}

const escapeRegExp = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/**
 * 검색어 해석
 *  - 빈 문자열: 필터 없음
 *  - /패턴/플래그: 정규식 (예: /^user_\d+/i)
 *  - 그 외: 대소문자 무시 키워드 부분 일치
 */
export const makeMatcher = (query: string): MatcherResult => {
  const q = query.trim();
  if (!q) return { matcher: null, error: null };

  const m = q.match(/^\/(.+)\/([a-z]*)$/s);
  try {
    const source = m ? m[1] : escapeRegExp(q);
    const flags = m ? m[2] : 'i';
    const plain = new RegExp(source, flags.replace(/[gy]/g, ''));
    const highlight = new RegExp(source, flags.includes('g') ? flags : flags + 'g');
    return { matcher: { test: (s) => plain.test(s), highlight }, error: null };
  } catch (e) {
    return { matcher: null, error: e instanceof Error ? e.message : String(e) };
  }
};

/**
 * 조건에 맞는 노드만 남긴다. 키 이름이 맞으면 그 노드의 하위 전체를 유지하고,
 * 값(문자열/숫자/불리언/null)이 맞으면 그 값과 상위 경로(조상 키)를 유지한다.
 * 아무것도 맞지 않으면 undefined.
 */
const prune = (v: unknown, test: (s: string) => boolean): unknown | undefined => {
  if (Array.isArray(v)) {
    const out = v.map((x) => prune(x, test)).filter((x) => x !== undefined);
    return out.length > 0 ? out : undefined;
  }
  if (v !== null && typeof v === 'object' && !(v instanceof ExactNumber)) {
    const out: Record<string, unknown> = {};
    for (const [k, val] of Object.entries(v as Record<string, unknown>)) {
      if (test(k)) out[k] = val;
      else {
        const p = prune(val, test);
        if (p !== undefined) out[k] = p;
      }
    }
    return Object.keys(out).length > 0 ? out : undefined;
  }
  return test(String(v)) ? v : undefined;
};

/* ------------------------------------------------------------------ 줄 목록 */

/**
 * 레코드 전체를 들여쓰기된 JSON 줄 목록으로 만들고, 선택한 컬럼의 줄을 표시한다.
 * matcher 가 있으면 조건에 맞는 노드만 남긴다.
 */
export const recordToJsonLines = (
  record: RecordField[],
  selected: string,
  matcher: JsonMatcher | null = null,
): JsonLine[] => {
  let fields = record.map((f, idx) => ({ idx, name: f.name, json: toJsonValue(f.value) as unknown }));

  if (matcher) {
    fields = fields.flatMap((f) => {
      if (matcher.test(f.name)) return [f]; // 컬럼명이 맞으면 값 전체 유지
      const p = prune(f.json, matcher.test);
      return p === undefined ? [] : [{ idx: f.idx, name: f.name, json: p }];
    });
    if (fields.length === 0) return [];
  }

  const lines: JsonLine[] = [{ text: '{', selected: false }];
  fields.forEach((field, i) => {
    const comma = i < fields.length - 1 ? ',' : '';
    const body = stringifyExact(field.json, 2).split('\n');
    body[0] = `  ${JSON.stringify(field.name)}: ${body[0]}`;
    for (let k = 1; k < body.length; k++) body[k] = '  ' + body[k];
    body[body.length - 1] += comma;
    body.forEach((text) => lines.push({ text, selected: field.name === selected, field: field.idx }));
  });
  lines.push({ text: '}', selected: false });
  return lines;
};
