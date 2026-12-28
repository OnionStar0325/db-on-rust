import { tokenize } from './sqlAliases';
import type { SqlToken } from './sqlAliases';
import { plainQQuotes } from './qQuote';
import { statementAtOffset } from './sqlStatements';
import type { SplitOptions } from './sqlStatements';

/** 문서 안의 범위 [start, end) */
export interface TextRange {
  start: number;
  end: number;
}

/**
 * 선택 영역 넓히기 (Ctrl+W): 지금 선택을 감싸는 다음 SQL 구조 단위.
 * 단어(문자열은 따옴표 안 → 따옴표 포함) → 한정 이름(`A.COL`) → 목록 항목/조건(`b + c AS x`, `x = 1`) → 괄호 안 → 괄호 포함
 * → 절(`WHERE ...`, `SELECT 목록` 등 키워드부터) → 문장 → 문서 전체. 더 넓힐 것이 없으면 null.
 * 좁히기(Ctrl+Shift+W)는 호출하는 쪽이 넓혀 온 단계를 되돌린다.
 */
export const expandSelection = (sql: string, sel: TextRange, opts: SplitOptions = {}): TextRange | null => {
  const cands = candidates(sql, sel, opts);
  const width = sel.end - sel.start;
  let best: TextRange | null = null;
  for (const c of cands) {
    if (c.start > sel.start || c.end < sel.end || c.end - c.start <= width) continue;
    if (!best || c.end - c.start < best.end - best.start) best = c;
  }
  return best;
};

/** 단일 단어 절 키워드 (두 단어짜리 GROUP BY / ORDER BY, JOIN 수식어는 따로) */
const CLAUSE_WORDS = new Set([
  'select', 'from', 'where', 'having', 'set', 'values', 'union', 'intersect', 'except', 'minus', 'limit', 'offset',
  'fetch', 'into', 'update', 'delete', 'insert', 'with', 'join', 'on', 'using', 'returning', 'connect', 'start',
]);
/** JOIN 앞에 붙어 절의 시작이 되는 단어 */
const JOIN_MODIFIERS = new Set(['left', 'right', 'inner', 'outer', 'full', 'cross', 'natural']);

const lower = (t: SqlToken | undefined) => (t && t.type === 'word' ? t.text.toLowerCase() : '');
const isName = (t: SqlToken | undefined) => !!t && (t.type === 'word' || t.type === 'quoted');

function candidates(sql: string, sel: TextRange, opts: SplitOptions): TextRange[] {
  const out: TextRange[] = [];
  const add = (start: number, end: number) => {
    if (end > start) out.push({ start, end });
  };
  const tokens = tokenize(opts.plsql ? plainQQuotes(sql) : sql);

  // 1) 커서/선택이 들어 있는 토큰 (선택이 없으면 커서에 닿은 토큰, 이름을 먼저)
  const touching = tokens.filter((t) => t.start <= sel.start && sel.end <= t.end);
  const tok = touching.find((t) => isName(t)) ?? touching.find((t) => t.type !== 'punct') ?? touching[0];
  if (tok) {
    if (tok.type === 'string' && tok.end - tok.start >= 2) add(tok.start + 1, tok.end - 1);
    add(tok.start, tok.end);
    // 2) 한정 이름 `schema.table.col` 전체
    const i = tokens.indexOf(tok);
    if (isName(tok)) {
      let a = i;
      let b = i;
      while (tokens[a - 1]?.text === '.' && isName(tokens[a - 2])) a -= 2;
      while (tokens[b + 1]?.text === '.' && isName(tokens[b + 2])) b += 2;
      if (b > a) add(tokens[a].start, tokens[b].end);
    }
  }

  // 3) 괄호: 선택을 감싸는 괄호마다 안쪽과 괄호 포함
  const pairs: [number, number][] = [];
  const stack: number[] = [];
  tokens.forEach((t, i) => {
    if (t.type !== 'punct') return;
    if (t.text === '(') stack.push(i);
    else if (t.text === ')' && stack.length) pairs.push([stack.pop()!, i]);
  });
  const enclosing = pairs
    .filter(([o, c]) => tokens[o].start < sel.start && sel.end <= tokens[c].end)
    .sort((x, y) => tokens[y[0]].start - tokens[x[0]].start); // 안쪽부터
  for (const [o, c] of enclosing) {
    if (c > o + 1) add(tokens[o + 1].start, tokens[c - 1].end);
    add(tokens[o].start, tokens[c].end);
  }

  // 4) 절과 목록 항목: 선택을 감싸는 괄호마다(그리고 문장) 그 안의 같은 단계 토큰으로 나눈다
  const stmt = statementAtOffset(sql, sel.start, opts);
  const stmtLo = tokens.findIndex((t) => t.start >= (stmt?.start ?? 0));
  const stmtHiRaw = tokens.findIndex((t) => t.start >= (stmt?.end ?? sql.length));
  const groups: [number, number][] = [...enclosing.map(([o, c]): [number, number] => [o + 1, c]), [stmtLo, stmtHiRaw < 0 ? tokens.length : stmtHiRaw]];
  for (const [lo, hi] of groups) {
    if (lo < 0 || hi <= lo) continue;
    // 같은 괄호 단계의 토큰 인덱스 (안쪽 괄호는 통째로 건너뛴다)
    const level: number[] = [];
    for (let i = lo; i < hi; i++) {
      level.push(i);
      // 안쪽 괄호는 여는 괄호와 닫는 괄호만 남긴다 (항목·절의 끝이 닫는 괄호까지 가도록)
      const pair = pairs.find(([o]) => o === i);
      if (pair && pair[1] < hi) {
        i = pair[1];
        level.push(i);
      }
    }
    const isClauseStart = (k: number) => {
      const w = lower(tokens[level[k]]);
      if ((w === 'group' || w === 'order' || w === 'partition') && lower(tokens[level[k + 1]]) === 'by') return true;
      if (JOIN_MODIFIERS.has(w)) return !JOIN_MODIFIERS.has(lower(tokens[level[k - 1]]));
      if (w === 'join') return !JOIN_MODIFIERS.has(lower(tokens[level[k - 1]]));
      return CLAUSE_WORDS.has(w);
    };
    const starts = level.map((_, k) => k).filter(isClauseStart);
    const endOf = (k: number) => tokens[level[k]].end;
    for (let s = 0; s < starts.length; s++) {
      const from = starts[s];
      const to = (s + 1 < starts.length ? starts[s + 1] : level.length) - 1;
      if (to < from) continue;
      const clauseStart = tokens[level[from]].start;
      const clauseEnd = endOf(to);
      if (clauseStart > sel.start || clauseEnd < sel.end) continue;
      add(clauseStart, clauseEnd);
      // 절 키워드 뒤의 내용을 쉼표·AND/OR 로 나눈 항목 (BETWEEN a AND b 의 AND 는 나누지 않는다)
      let body = from + 1;
      while (body <= to && ['by', 'join', 'outer', 'distinct', 'all'].includes(lower(tokens[level[body]]))) body++;
      if (body > to) continue;
      add(tokens[level[body]].start, clauseEnd);
      let itemStart = body;
      let between = false;
      for (let k = body; k <= to + 1; k++) {
        const w = k <= to ? lower(tokens[level[k]]) : '';
        const sep = k > to || tokens[level[k]].text === ',' || ((w === 'and' && !between) || w === 'or');
        if (w === 'between') between = true;
        else if (w === 'and' && between) between = false;
        if (!sep) continue;
        if (k > itemStart) {
          const a = tokens[level[itemStart]].start;
          const b = endOf(k - 1);
          if (a <= sel.start && sel.end <= b) add(a, b);
        }
        itemStart = k + 1;
      }
    }
  }

  // 5) 문장, 6) 문서 전체
  if (stmt) add(stmt.start, stmt.end);
  const lead = sql.length - sql.trimStart().length;
  add(lead, sql.trimEnd().length);
  add(0, sql.length);
  return out;
}
