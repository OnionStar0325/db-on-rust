/**
 * 쿼리 비교 도우미: SQL 텍스트의 주석 범위와 "주석만 다른 차이" 판정.
 * 비교 창은 차이를 두 가지로 칠한다: 코드가 다른 부분(강조 색)과 주석만 다른 부분(회색).
 */

/** 문서 안의 범위 [start, end) */
export interface TextSpan {
  start: number;
  end: number;
}

const isIdentChar = (ch: string | undefined): boolean => !!ch && /[\p{L}\p{N}_$#@]/u.test(ch);
const Q_CLOSE: Record<string, string> = { '[': ']', '{': '}', '(': ')', '<': '>' };

/**
 * 주석 범위 (`-- …` 줄 끝까지, `/* … *\/`).
 * 문자열('...', Oracle q'[...]', PostgreSQL $$...$$ / $tag$...$tag$)과 따옴표 이름("...", `...`, [...]) 안의 기호는 주석이 아니다
 */
export const commentRanges = (sql: string): TextSpan[] => {
  const out: TextSpan[] = [];
  const n = sql.length;
  let i = 0;
  while (i < n) {
    const c = sql[i];
    // Oracle 대체 따옴표 문자열: q'X...X' / nq'X...X' (X 가 [ { ( < 이면 짝이 되는 닫는 괄호)
    const qAt = (c === 'q' || c === 'Q') && !isIdentChar(sql[i - 1]) ? i : (c === 'n' || c === 'N') && (sql[i + 1] === 'q' || sql[i + 1] === 'Q') && !isIdentChar(sql[i - 1]) ? i + 1 : -1;
    if (qAt >= 0 && sql[qAt + 1] === "'" && qAt + 2 < n) {
      const open = sql[qAt + 2];
      const e = sql.indexOf((Q_CLOSE[open] ?? open) + "'", qAt + 3);
      i = e < 0 ? n : e + 2;
      continue;
    }
    // PostgreSQL 달러 따옴표 문자열: $$...$$ / $tag$...$tag$ ($1 같은 바인드 변수와 이름 안의 $ 는 아니다)
    if (c === '$' && !isIdentChar(sql[i - 1])) {
      const m = /^\$([A-Za-z_][A-Za-z0-9_]*)?\$/.exec(sql.slice(i, i + 64));
      if (m) {
        const e = sql.indexOf(m[0], i + m[0].length);
        i = e < 0 ? n : e + m[0].length;
        continue;
      }
    }
    if (c === '-' && sql[i + 1] === '-') {
      const s = i;
      while (i < n && sql[i] !== '\n') i++;
      out.push({ start: s, end: i });
    } else if (c === '/' && sql[i + 1] === '*') {
      const s = i;
      const e = sql.indexOf('*/', i + 2);
      i = e < 0 ? n : e + 2;
      out.push({ start: s, end: i });
    } else if (c === "'" || c === '"' || c === '`' || c === '[') {
      const close = c === '[' ? ']' : c;
      i++;
      while (i < n) {
        if (sql[i] === close) {
          // 문자열 안의 '' 는 따옴표 하나
          if (close === "'" && sql[i + 1] === "'") {
            i += 2;
            continue;
          }
          i++;
          break;
        }
        i++;
      }
    } else {
      i++;
    }
  }
  return out;
};

/** [start, end) 의 공백이 아닌 글자가 모두 주석 안인지 (빈 범위는 true) */
export const isCommentOnly = (sql: string, comments: TextSpan[], start: number, end: number): boolean => {
  let k = 0;
  for (let i = start; i < end; i++) {
    if (/\s/.test(sql[i])) continue;
    while (k < comments.length && comments[k].end <= i) k++;
    const c = comments[k];
    if (!c || i < c.start) return false;
  }
  return true;
};

/** 줄 범위 [start, endExclusive) (1부터). start === endExclusive 이면 빈 범위: start 줄 앞 자리 */
export interface LineSpan {
  start: number;
  endExclusive: number;
}

/** 대상 문서의 편집 한 건 (Monaco 위치: 줄·열 모두 1부터) */
export interface LineEdit {
  startLine: number;
  startColumn: number;
  endLine: number;
  endColumn: number;
  text: string;
}

/**
 * 차이 한 건을 반대쪽으로 동기화하는 편집: 대상의 줄 범위를 원본의 줄 범위 내용으로 바꾼다.
 * 빈 범위(한쪽에만 있는 줄)는 줄을 끼워 넣거나 지운다. 문서 끝에서는 앞 줄의 줄바꿈까지 다룬다.
 * 바꿀 것이 없으면 null
 */
export const syncLinesEdit = (src: string[], s: LineSpan, dst: string[], d: LineSpan, eol = '\n'): LineEdit | null => {
  const chunk = src.slice(s.start - 1, s.endExclusive - 1);
  const n = dst.length;
  const endOf = (line: number) => dst[line - 1].length + 1;
  if (d.start < d.endExclusive) {
    if (chunk.length > 0) {
      const last = d.endExclusive - 1;
      return { startLine: d.start, startColumn: 1, endLine: last, endColumn: endOf(last), text: chunk.join(eol) };
    }
    // 대상에만 있는 줄 지우기
    if (d.endExclusive <= n) return { startLine: d.start, startColumn: 1, endLine: d.endExclusive, endColumn: 1, text: '' };
    if (d.start > 1) return { startLine: d.start - 1, startColumn: endOf(d.start - 1), endLine: n, endColumn: endOf(n), text: '' };
    return { startLine: 1, startColumn: 1, endLine: n, endColumn: endOf(n), text: '' };
  }
  if (chunk.length === 0) return null;
  // 원본에만 있는 줄 끼워 넣기
  if (d.start <= n) return { startLine: d.start, startColumn: 1, endLine: d.start, endColumn: 1, text: chunk.join(eol) + eol };
  return { startLine: n, startColumn: endOf(n), endLine: n, endColumn: endOf(n), text: eol + chunk.join(eol) };
};

/** pos(빈 범위의 자리)가 주석 안인지. 줄 주석은 끝(줄바꿈 앞)에 붙여 써도 주석이고, 주석 시작 기호 앞은 주석이 아니다 */
export const insideComment = (sql: string, comments: TextSpan[], pos: number): boolean =>
  comments.some((c) => pos > c.start && (pos < c.end || (pos === c.end && sql.startsWith('--', c.start))));

/** [start, end) 에서 주석을 빼고 공백을 하나로 줄인 코드 (주석·공백만 다르면 같은 값) */
export const codeOf = (sql: string, comments: TextSpan[], start: number, end: number): string => {
  let out = '';
  let i = start;
  for (const c of comments) {
    if (c.end <= i) continue;
    if (c.start >= end) break;
    out += sql.slice(i, Math.max(i, c.start)) + ' ';
    i = Math.max(i, c.end);
  }
  if (i < end) out += sql.slice(i, end);
  return out.replace(/\s+/g, ' ').trim();
};

/** 비교할 한쪽의 범위 */
export interface SideRange {
  sql: string;
  comments: TextSpan[];
  start: number;
  end: number;
}

/**
 * 글자 차이 한 건이 주석(·공백)만의 차이인지: 양쪽 모두 바뀐 글자가 주석·공백 안이어야 한다.
 * 한쪽이 빈 범위(글자를 넣거나 뺀 자리)이면 그 자리가 주석 안이어야 한다
 * (주석 기호를 지워 코드를 살리거나, 코드를 주석으로 덮은 차이는 코드 차이)
 */
export const isCommentChange = (a: SideRange, b: SideRange): boolean =>
  [a, b].every((x) => (x.start === x.end ? insideComment(x.sql, x.comments, x.start) : isCommentOnly(x.sql, x.comments, x.start, x.end)));
