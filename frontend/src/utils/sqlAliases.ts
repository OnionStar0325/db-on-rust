/**
 * 문장 안의 테이블 별칭/인라인 뷰/CTE 정의 찾기 (에디터 Ctrl+클릭 이동, 별칭 hover, Ctrl+Q 정의 보기용).
 *
 * 스키마 캐시 없이 문장 텍스트만 본다.
 *  - FROM / JOIN / UPDATE / INTO / CROSS·OUTER APPLY 뒤와 FROM 목록의 쉼표 뒤: `이름[.이름...] [AS] 별칭` 또는 `( 서브쿼리 ) [AS] 별칭`
 *  - 별칭이 없는 테이블은 테이블 이름(마지막 부분)을 별칭으로 본다 (`EMP.ID` 의 EMP)
 *  - `WITH 이름 [(컬럼...)] AS ( ... )` 는 CTE 정의. FROM 에서 그 이름을 쓰면 CTE 로 이동한다
 * 같은 별칭이 여러 서브쿼리에 있으면 사용 위치를 감싸는 가장 안쪽 괄호 범위의 정의를 쓴다.
 */

export interface SqlToken {
  type: 'word' | 'quoted' | 'string' | 'number' | 'punct';
  text: string;
  start: number;
  /** exclusive */
  end: number;
}

export interface AliasTarget {
  kind: 'table' | 'subquery';
  /** 테이블 이름(`HR.EMP`) 또는 괄호를 포함한 서브쿼리 원문 */
  text: string;
  start: number;
  end: number;
  /** 테이블이면 따옴표를 벗긴 이름 부분 (`['HR', 'EMP']`) */
  parts?: string[];
}

export interface AliasDef {
  /** 따옴표를 벗긴 별칭 */
  alias: string;
  /** 별칭 토큰 위치 (별칭이 없는 테이블은 테이블 이름의 마지막 부분) */
  aliasStart: number;
  aliasEnd: number;
  target: AliasTarget;
  /** CTE 정의 (`WITH x AS (...)`) */
  cte?: boolean;
  /** 이 정의가 보이는 범위 [scopeStart, scopeEnd) */
  scopeStart: number;
  scopeEnd: number;
}

const WORD_START = /[A-Za-z_\u0080-￿]/;
// `@` 는 이름에 넣지 않는다 (Oracle db 링크 `EMP@REMOTE`)
const WORD_PART = /[\w$#\u0080-￿]/;

export const tokenize = (sql: string): SqlToken[] => {
  const out: SqlToken[] = [];
  let i = 0;
  const n = sql.length;
  while (i < n) {
    const c = sql[i];
    if (/\s/.test(c)) {
      i++;
    } else if (c === '-' && sql[i + 1] === '-') {
      while (i < n && sql[i] !== '\n') i++;
    } else if (c === '/' && sql[i + 1] === '*') {
      const e = sql.indexOf('*/', i + 2);
      i = e < 0 ? n : e + 2;
    } else if (c === "'") {
      let j = i + 1;
      while (j < n) {
        if (sql[j] === "'" && sql[j + 1] === "'") j += 2;
        else if (sql[j] === "'") break;
        else j++;
      }
      out.push({ type: 'string', text: sql.slice(i, j + 1), start: i, end: Math.min(j + 1, n) });
      i = j + 1;
    } else if (c === '"' || c === '`' || c === '[') {
      const close = c === '[' ? ']' : c;
      const e = sql.indexOf(close, i + 1);
      const j = e < 0 ? n : e + 1;
      out.push({ type: 'quoted', text: sql.slice(i, j), start: i, end: j });
      i = j;
    } else if (WORD_START.test(c)) {
      let j = i + 1;
      while (j < n && WORD_PART.test(sql[j])) j++;
      out.push({ type: 'word', text: sql.slice(i, j), start: i, end: j });
      i = j;
    } else if (/[0-9]/.test(c)) {
      let j = i + 1;
      while (j < n && /[0-9.]/.test(sql[j])) j++;
      out.push({ type: 'number', text: sql.slice(i, j), start: i, end: j });
      i = j;
    } else {
      out.push({ type: 'punct', text: c, start: i, end: i + 1 });
      i++;
    }
  }
  return out;
};

/** 따옴표를 벗긴 이름 */
export const unquoteName = (s: string): string => s.replace(/^["`[]|["`\]]$/g, '');

const upper = (t: SqlToken | undefined) => (t && t.type === 'word' ? t.text.toUpperCase() : '');

/** 테이블 자리를 여는 키워드 */
const TABLE_KEYWORDS = new Set(['FROM', 'JOIN', 'UPDATE', 'INTO']);
/** FROM 목록을 끝내는 키워드 */
const CLAUSE_END = new Set([
  'WHERE', 'GROUP', 'ORDER', 'HAVING', 'UNION', 'INTERSECT', 'EXCEPT', 'MINUS', 'CONNECT', 'START', 'LIMIT', 'FETCH',
  'OFFSET', 'WINDOW', 'QUALIFY', 'SET', 'ON', 'USING', 'VALUES', 'SELECT', 'RETURNING', 'MODEL',
]);
/** 별칭이 될 수 없는 단어 (테이블 다음에 오는 키워드) */
const NOT_ALIAS = new Set([
  ...CLAUSE_END, 'JOIN', 'LEFT', 'RIGHT', 'INNER', 'OUTER', 'FULL', 'CROSS', 'NATURAL', 'LATERAL', 'APPLY', 'WITH',
  'PIVOT', 'UNPIVOT', 'SAMPLE', 'PARTITION', 'TABLESAMPLE', 'AS', 'FOR', 'AND', 'OR', 'NOT', 'WHEN', 'THEN', 'ELSE',
  'END', 'MERGE', 'DEFAULT', 'NOLOCK', 'STRAIGHT_JOIN', 'USE', 'FORCE', 'IGNORE', 'INDEX',
]);

export const isName = (t: SqlToken | undefined) => !!t && (t.type === 'word' || t.type === 'quoted');

/** 괄호 짝: 여는 괄호 토큰 인덱스 → 닫는 괄호 토큰 인덱스 */
const matchParens = (tokens: SqlToken[]): Map<number, number> => {
  const pairs = new Map<number, number>();
  const stack: number[] = [];
  tokens.forEach((t, i) => {
    if (t.text === '(' && t.type === 'punct') stack.push(i);
    else if (t.text === ')' && t.type === 'punct' && stack.length) pairs.set(stack.pop()!, i);
  });
  return pairs;
};

export const findAliases = (sql: string): AliasDef[] => {
  const tokens = tokenize(sql);
  const pairs = matchParens(tokens);
  const defs: AliasDef[] = [];
  // 토큰마다 감싸는 괄호 범위
  const scopeOf: { start: number; end: number }[] = [];
  const stack: { start: number; end: number }[] = [{ start: 0, end: sql.length }];
  tokens.forEach((t, i) => {
    if (t.type === 'punct' && t.text === ')' && stack.length > 1) stack.pop();
    scopeOf[i] = stack[stack.length - 1];
    if (t.type === 'punct' && t.text === '(') {
      const close = pairs.get(i);
      stack.push({ start: t.end, end: close !== undefined ? tokens[close].start : sql.length });
    }
  });
  // 같은 괄호 범위 안의 UNION / INTERSECT / EXCEPT / MINUS 위치: 가지마다 FROM 이 따로다
  // (`SELECT a.x FROM t1 a UNION ALL SELECT a.y FROM t2 a` 의 두 번째 a 는 t2)
  const setOps = new Map<number, number[]>();
  tokens.forEach((t, i) => {
    if (['UNION', 'INTERSECT', 'EXCEPT', 'MINUS'].includes(upper(t))) {
      const key = scopeOf[i].start;
      setOps.set(key, [...(setOps.get(key) ?? []), t.start]);
    }
  });
  /** i 번째 토큰이 속한 집합 연산 가지 (없으면 괄호 범위 그대로) */
  const branchOf = (i: number): { start: number; end: number } => {
    const scope = scopeOf[i];
    const ops = setOps.get(scope.start);
    if (!ops) return scope;
    const pos = tokens[i].start;
    const before = ops.filter((p) => p <= pos);
    const after = ops.filter((p) => p > pos);
    return { start: before.length ? before[before.length - 1] : scope.start, end: after.length ? after[0] : scope.end };
  };

  /** i 위치의 테이블 참조를 읽고 다음 토큰 인덱스를 돌려준다 */
  const readRef = (i: number): number => {
    let k = i;
    if (upper(tokens[k]) === 'LATERAL' || upper(tokens[k]) === 'ONLY') k++;
    const first = tokens[k];
    if (!first) return k;
    let target: AliasTarget | null = null;
    let next = k;
    // 서브쿼리는 안쪽도 이어서 훑는다 (안쪽 FROM 의 별칭). 별칭은 닫는 괄호 뒤에서 읽는다
    let resumeAt = -1;
    if (first.type === 'punct' && first.text === '(') {
      const close = pairs.get(k);
      if (close === undefined) return k + 1;
      target = { kind: 'subquery', text: sql.slice(first.start, tokens[close].end), start: first.start, end: tokens[close].end };
      next = close + 1;
      resumeAt = k + 1;
    } else if (isName(first) && !NOT_ALIAS.has(upper(first))) {
      const parts: SqlToken[] = [first];
      next = k + 1;
      while (tokens[next]?.text === '.' && isName(tokens[next + 1])) {
        parts.push(tokens[next + 1]);
        next += 2;
      }
      // 함수 호출(TABLE(...), 테이블 함수)은 건너뛴다
      if (tokens[next]?.text === '(') {
        const close = pairs.get(next);
        return close !== undefined ? close + 1 : next + 1;
      }
      const last = parts[parts.length - 1];
      target = { kind: 'table', text: sql.slice(first.start, last.end), start: first.start, end: last.end, parts: parts.map((p) => unquoteName(p.text)) };
    }
    if (!target) return k + 1;
    // Oracle db 링크 (`EMP@REMOTE`)
    if (tokens[next]?.text === '@' && isName(tokens[next + 1])) next += 2;
    let aliasTok: SqlToken | undefined;
    if (upper(tokens[next]) === 'AS' && isName(tokens[next + 1])) {
      aliasTok = tokens[next + 1];
      next += 2;
    } else if (isName(tokens[next]) && !NOT_ALIAS.has(upper(tokens[next]))) {
      aliasTok = tokens[next];
      next += 1;
    }
    const scope = branchOf(k);
    if (aliasTok) {
      defs.push({ alias: unquoteName(aliasTok.text), aliasStart: aliasTok.start, aliasEnd: aliasTok.end, target, scopeStart: scope.start, scopeEnd: scope.end });
    } else if (target.kind === 'table') {
      const last = target.parts![target.parts!.length - 1];
      const lastTok = tokens[next - 1];
      defs.push({ alias: last, aliasStart: lastTok.start, aliasEnd: lastTok.end, target, scopeStart: scope.start, scopeEnd: scope.end });
    }
    return resumeAt >= 0 ? resumeAt : next;
  };

  // 괄호 깊이(범위 시작)별로 FROM 목록 안인지
  const inFrom = new Map<number, boolean>();
  const isMerge = upper(tokens[0]) === 'MERGE';
  let i = 0;
  while (i < tokens.length) {
    const t = tokens[i];
    const u = upper(t);
    const scopeKey = scopeOf[i].start;
    // `WITH (NOLOCK)` 같은 테이블 힌트는 다음 토큰이 괄호라 CTE 가 아니다
    if (u === 'WITH' && isName(tokens[i + 1])) {
      // CTE 목록: name [(cols)] AS ( ... ) [, name ...]
      let k = i + 1 + (upper(tokens[i + 1]) === 'RECURSIVE' ? 1 : 0);
      while (isName(tokens[k])) {
        const nameTok = tokens[k];
        let j = k + 1;
        if (tokens[j]?.text === '(' && upper(tokens[(pairs.get(j) ?? j) + 1]) === 'AS') j = (pairs.get(j) ?? j) + 1;
        if (upper(tokens[j]) !== 'AS') break;
        j++;
        if (upper(tokens[j]) === 'MATERIALIZED' || (upper(tokens[j]) === 'NOT' && upper(tokens[j + 1]) === 'MATERIALIZED')) j += upper(tokens[j]) === 'NOT' ? 2 : 1;
        const close = tokens[j]?.text === '(' ? pairs.get(j) : undefined;
        if (close === undefined) break;
        const scope = scopeOf[k];
        defs.push({
          alias: unquoteName(nameTok.text),
          aliasStart: nameTok.start,
          aliasEnd: nameTok.end,
          cte: true,
          target: { kind: 'subquery', text: sql.slice(tokens[j].start, tokens[close].end), start: tokens[j].start, end: tokens[close].end },
          scopeStart: scope.start,
          scopeEnd: scope.end,
        });
        k = close + 1;
        if (tokens[k]?.text !== ',') break;
        k++;
      }
      i++;
      continue;
    }
    if (TABLE_KEYWORDS.has(u)) {
      // DELETE FROM / INSERT INTO / MERGE INTO 도 테이블 자리
      inFrom.set(scopeKey, u === 'FROM');
      i = readRef(i + 1);
      continue;
    }
    if (t.type === 'punct' && t.text === ',' && inFrom.get(scopeKey)) {
      i = readRef(i + 1);
      continue;
    }
    // SQL Server / Oracle `CROSS APPLY (...) v`, `OUTER APPLY (...) v`: FROM 목록 안의 테이블 자리
    if (u === 'APPLY' && ['CROSS', 'OUTER'].includes(upper(tokens[i - 1]))) {
      i = readRef(i + 1);
      continue;
    }
    if (CLAUSE_END.has(u)) inFrom.set(scopeKey, false);
    // MERGE ... USING (src) s
    if (u === 'USING' && isMerge && scopeKey === 0) {
      i = readRef(i + 1);
      continue;
    }
    i++;
  }
  return defs;
};

/**
 * `excluded` (ON CONFLICT DO UPDATE), `inserted` / `deleted` (SQL Server OUTPUT) 가 가리키는 대상 테이블.
 * 대상을 FROM 의 별칭으로 부르면(`UPDATE a ... FROM t a`) 그 별칭의 테이블이다
 */
const pseudoTable = (sql: string, name: string, offset: number, defs: AliasDef[]): AliasDef | null => {
  if (!['excluded', 'inserted', 'deleted'].includes(name)) return null;
  const words = tokenize(sql).map(upper);
  const used = name === 'excluded' ? words.some((w, i) => w === 'ON' && words[i + 1] === 'CONFLICT') : words.includes('OUTPUT');
  // `MERGE t USING s`: INTO 가 없으면 대상을 읽지 않는다
  if (!used || words.some((w, i) => w === 'MERGE' && words[i + 1] !== 'INTO')) return null;
  const visible = defs.filter((d) => !d.cte && offset >= d.scopeStart && offset <= d.scopeEnd);
  const target = visible[0];
  if (target?.target.kind !== 'table') return null;
  const written = target.target.parts!;
  return visible.find((d) => d !== target && written.length === 1 && d.alias.toLowerCase() === written[0].toLowerCase()) ?? target;
};

/**
 * `offset` 에서 쓰인 별칭/테이블 이름 `name` 의 정의. 사용 위치를 감싸는 가장 안쪽 범위의 정의를 고르고,
 * 그 정의가 CTE 이름을 가리키는 테이블이면 CTE 정의를 돌려준다.
 */
export const resolveAlias = (sql: string, name: string, offset: number, defs: AliasDef[] = findAliases(sql)): AliasDef | null => {
  const key = unquoteName(name).toLowerCase();
  const pick = (cands: AliasDef[]) =>
    cands
      .filter((d) => offset >= d.scopeStart && offset <= d.scopeEnd)
      .sort((a, b) => a.scopeEnd - a.scopeStart - (b.scopeEnd - b.scopeStart) || Number(!!a.cte) - Number(!!b.cte))[0] ?? null;
  let def = pick(defs.filter((d) => d.alias.toLowerCase() === key)) ?? pseudoTable(sql, key, offset, defs);
  if (!def) return null;
  // FROM x (x 는 CTE) → CTE 정의
  if (!def.cte && def.target.kind === 'table' && def.target.parts?.length === 1) {
    const cte = defs.find((d) => d.cte && d.alias.toLowerCase() === def!.target.parts![0].toLowerCase());
    if (cte) def = cte;
  }
  return def;
};

/**
 * offset 이 FROM / JOIN / UPDATE / INTO 자리의 테이블 이름(`HR.EMP` 전체, 별칭 제외) 위이면 그 이름.
 * CTE 이름을 가리키면 테이블이 아니므로 null
 */
export const tableRefAt = (sql: string, offset: number, defs: AliasDef[] = findAliases(sql)): { parts: string[]; start: number; end: number } | null => {
  const def = defs.find((d) => !d.cte && d.target.kind === 'table' && offset >= d.target.start && offset <= d.target.end);
  if (!def) return null;
  const parts = def.target.parts!;
  if (parts.length === 1 && defs.some((d) => d.cte && d.alias.toLowerCase() === parts[0].toLowerCase())) return null;
  return { parts, start: def.target.start, end: def.target.end };
};

/** offset 위치의 이름과 그 앞의 한정자 (`HR.EMP` 에서 EMP 위 → { name: 'EMP', qualifier: 'HR' }) */
export const nameAt = (sql: string, offset: number): { name: string; start: number; end: number; qualifier?: string; followedByDot: boolean } | null => {
  const tokens = tokenize(sql);
  const idx = tokens.findIndex((t) => offset >= t.start && offset <= t.end && isName(t));
  if (idx < 0) return null;
  const t = tokens[idx];
  const qualifier = tokens[idx - 1]?.text === '.' && isName(tokens[idx - 2]) ? unquoteName(tokens[idx - 2].text) : undefined;
  return { name: unquoteName(t.text), start: t.start, end: t.end, qualifier, followedByDot: tokens[idx + 1]?.text === '.' };
};

/**
 * offset 이 프로시저/함수 호출 이름(`HR.GET_SAL` 전체) 위이면 그 이름.
 *  - 이름 바로 뒤에 `(` 가 오는 호출 (`get_sal(1)`, `FROM my_func(1) f`)
 *  - `EXEC` / `EXECUTE` / `CALL` 뒤의 이름 (괄호 없는 `EXEC dbo.proc @a = 1`)
 * 테이블 자리(`INSERT INTO t (a)`, `CREATE TABLE t (`), 별칭·CTE 이름, `exclude`(대문자 키워드·내장 함수)는 제외한다.
 */
const NOT_ROUTINE_AFTER = new Set(['INTO', 'TABLE', 'VIEW', 'INDEX', 'REFERENCES', 'KEY', 'ON', 'UPDATE', 'TYPE']);

export const routineRefAt = (
  sql: string,
  offset: number,
  exclude: ReadonlySet<string> = new Set(),
  defs: AliasDef[] = findAliases(sql),
): { parts: string[]; start: number; end: number } | null => {
  const tokens = tokenize(sql);
  const idx = tokens.findIndex((t) => offset >= t.start && offset <= t.end && isName(t));
  if (idx < 0) return null;
  // 점으로 이어진 이름 전체
  let a = idx;
  while (tokens[a - 1]?.text === '.' && isName(tokens[a - 2])) a -= 2;
  let b = idx;
  while (tokens[b + 1]?.text === '.' && isName(tokens[b + 2])) b += 2;
  const parts: string[] = [];
  for (let i = a; i <= b; i += 2) parts.push(unquoteName(tokens[i].text));
  const start = tokens[a].start;
  const end = tokens[b].end;
  const prev = upper(tokens[a - 1]);
  const called = tokens[b + 1]?.text === '(' && tokens[b + 1].type === 'punct';
  const executed = ['EXEC', 'EXECUTE', 'CALL'].includes(prev);
  if (!called && !executed) return null;
  // 테이블·인덱스 이름 뒤의 컬럼 목록 (`INSERT INTO t (a)`, `CREATE TABLE t (`, `REFERENCES t (id)`)
  if (NOT_ROUTINE_AFTER.has(prev)) return null;
  // 따옴표 없는 한 단어가 키워드·내장 함수면 아니다 (`IN (`, `COUNT(`)
  if (parts.length === 1 && tokens[a].type === 'word' && exclude.has(parts[0].toUpperCase())) return null;
  const cteName = (d: AliasDef) => d.cte && parts.length === 1 && d.alias.toLowerCase() === parts[0].toLowerCase();
  if (!executed && defs.some((d) => d.aliasStart === start || (!d.cte && d.target.kind === 'table' && d.target.start === start) || cteName(d))) return null;
  return { parts, start, end };
};
