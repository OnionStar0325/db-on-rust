import { findAliases, isName, tokenize, unquoteName } from './sqlAliases';
import { isDatepart } from './sqlDateparts';
import { plainQQuotes } from './qQuote';
import { statementAtOffset } from './sqlStatements';
import type { SplitOptions } from './sqlStatements';

/** 문서 안의 범위 [start, end) */
export interface Occurrence {
  start: number;
  end: number;
}

/**
 * 같은 이름 찾기 (에디터의 선택 영역 하이라이트와 Alt+J 다음 항목 선택).
 * 선택 [start, end) 가 이름(단어 또는 따옴표 이름) 하나 전체일 때만 문자 단위 대신 이 기준을 쓴다. 범위는 커서가 있는 문장.
 *  - 별칭(`FROM EMP A` 의 A, `A.DEPT_ID` 의 A)을 고르면 같은 이름의 별칭 정의와 `A.` 한정자만 (컬럼명·문자열 속 A 제외).
 *    별칭이 없는 테이블은 테이블 이름이 별칭이다 (`FROM EMP` 의 EMP, `EMP.ID` 의 EMP)
 *  - 그 밖의 이름(컬럼명, 테이블명, 키워드)은 같은 이름의 이름 토큰 전체 (한정자는 상관없음, 대소문자 무시).
 *    별칭으로 쓰인 같은 이름, 이름의 일부(DEPT_ID2), 문자열과 주석은 제외
 *  - SQL Server·MySQL·Oracle 의 날짜 부분(`DATEADD(day, ...)`, `INTERVAL 1 DAY`, `(a - b) DAY TO SECOND` 의 day)은 같은 날짜 부분끼리만 (이름이 같은 컬럼과 섞지 않는다)
 * 이름 하나 전체가 아닌 선택이면 null (호출하는 쪽이 문자 단위로 처리한다). 결과는 문서 순서이고 선택 자신도 들어 있다
 */
export const nameOccurrences = (sql: string, start: number, end: number, opts: SplitOptions = {}): Occurrence[] | null => {
  if (end <= start) return null;
  const stmt = statementAtOffset(sql, start, opts);
  if (!stmt || start < stmt.start || end > stmt.end) return null;
  const raw = sql.slice(stmt.start, stmt.end);
  const text = opts.plsql ? plainQQuotes(raw) : raw;
  const base = stmt.start;
  const tokens = tokenize(text);
  const selIdx = tokens.findIndex((t) => t.start + base === start && t.end + base === end && isName(t));
  if (selIdx < 0) return null;

  const defs = findAliases(text);
  const aliasStarts = new Set(defs.map((d) => d.aliasStart));
  const aliasNames = new Set(defs.map((d) => d.alias.toLowerCase()));
  const keyOf = (i: number) => unquoteName(tokens[i].text).toLowerCase();
  // 별칭 자리: 별칭 정의이거나, 별칭 이름이 `이름.` 의 맨 앞 한정자로 쓰인 곳
  const isAliasRef = (i: number) =>
    aliasNames.has(keyOf(i)) &&
    (aliasStarts.has(tokens[i].start) || (tokens[i + 1]?.text === '.' && tokens[i - 1]?.text !== '.'));

  const key = keyOf(selIdx);
  const alias = isAliasRef(selIdx);
  const datepart = isDatepart(tokens, selIdx, opts);
  const out: Occurrence[] = [];
  tokens.forEach((t, i) => {
    if (!isName(t) || keyOf(i) !== key || isAliasRef(i) !== alias || isDatepart(tokens, i, opts) !== datepart) return;
    out.push({ start: t.start + base, end: t.end + base });
  });
  return out;
};

/**
 * Alt+J: 이미 고른 범위들 다음의 같은 이름 (마지막으로 고른 범위 뒤에서 찾고, 없으면 문장 처음부터). 더 없으면 null
 */
export const nextOccurrence = (all: Occurrence[], chosen: Occurrence[]): Occurrence | null => {
  const taken = (o: Occurrence) => chosen.some((c) => c.start === o.start && c.end === o.end);
  const last = chosen[chosen.length - 1];
  const after = all.find((o) => o.start >= (last?.end ?? 0) && !taken(o));
  return after ?? all.find((o) => !taken(o)) ?? null;
};
