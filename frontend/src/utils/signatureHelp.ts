/**
 * 내장 함수의 인자 도움말: 커서가 어느 함수의 몇 번째 인자에 있는지 찾는다.
 *
 * 인자 모양은 공식 문서의 글이다 (`CAST(expr AS type)`, `TRIM([characters FROM] string)`, `CONCAT(X, ...)`).
 * 인자는 쉼표뿐 아니라 `AS`, `FROM`, `USING` 같은 단어로도 나뉘므로 모양과 입력을 같은 규칙으로 나눠 견준다.
 */
import type { Builtin, BuiltinSet } from './sqlBuiltins';
import type { SqlToken } from './sqlAliases';
import { tokenize } from './sqlAliases';
import type { DatabaseKind } from '../types';

/** 인자를 나누는 단어. 모양에 있는 것만 뜻이 있다 */
const SEPARATORS = new Set([
  'AS', 'FROM', 'FOR', 'IN', 'USING', 'PLACING', 'SIMILAR', 'ESCAPE', 'SEPARATOR', 'RETURNING', 'PASSING', 'COLUMNS', 'ORDER', 'VALUE',
  'USE', 'PARAMETERS', 'FORMAT', 'VERSION', 'STANDALONE', 'DEFAULT', 'AT',
]);

export interface FormParam {
  /** 모양 글자 안의 위치 [start, end) */
  start: number;
  end: number;
  /** 앞에 있는 단어 (`AS`). 쉼표로 나뉘었거나 첫 인자면 빈 문자열 */
  word: string;
}

export interface ParsedForm {
  label: string;
  params: FormParam[];
  /** 되풀이하는 인자의 첫 번호와 끝 번호 */
  repeat: [number, number] | null;
  /** `TRIM([characters FROM] string)`: 이 단어를 쓰지 않았으면 처음부터 다음 인자다 */
  optionalUntil: { word: string; param: number } | null;
}

const cache = new Map<string, ParsedForm>();

/** 인자 모양을 인자별 위치로 나눈다 */
export const parseForm = (label: string): ParsedForm => {
  let parsed = cache.get(label);
  if (!parsed) {
    parsed = splitForm(label);
    cache.set(label, parsed);
  }
  return parsed;
};

const splitForm = (label: string): ParsedForm => {
  const none: ParsedForm = { label, params: [], repeat: null, optionalUntil: null };
  const open = label.indexOf('(');
  if (open < 0) return none;
  const params: FormParam[] = [];
  // 괄호 깊이와, `[` 마다 그 안에서 시작한 첫 인자 번호 (inParam: 앞 인자 바로 뒤에서 열렸다)
  let depth = 1;
  const brackets: { first: number; inParam: boolean }[] = [];
  // `[, 'delimiter'] [ON OVERFLOW …]`: 인자를 담은 `[ ]` 가 닫히면 그 인자는 거기까지
  let closed = false;
  let repeat: [number, number] | null = null;
  let optionalUntil: ParsedForm['optionalUntil'] = null;
  let word = '';
  let from = -1;
  let to = -1;
  const flush = () => {
    if (from >= 0) {
      if (label.slice(from, to) === '...') {
        if (params.length) repeat = [params.length - 1, params.length - 1];
      } else params.push({ start: from, end: to, word });
    }
    from = -1;
    word = '';
    closed = false;
  };
  const extend = (a: number, b: number) => {
    if (closed) return;
    if (from < 0) from = a;
    to = b;
  };
  let i = open + 1;
  for (; i < label.length; i++) {
    const c = label[i];
    if (c === "'") {
      const e = label.indexOf("'", i + 1);
      const end = e < 0 ? label.length : e + 1;
      extend(i, end);
      i = end - 1;
    } else if (c === '(') {
      depth++;
      extend(i, i + 1);
    } else if (c === ')') {
      if (--depth === 0) break;
      extend(i, i + 1);
    } else if (depth > 1) {
      if (/\S/.test(c)) extend(i, i + 1);
    } else if (c === ',') {
      flush();
    } else if (c === '[') {
      // `anyarray[]` 는 배열 형의 이름
      if (label[i + 1] === ']') extend(i, ++i + 1);
      // 안에서 첫 인자가 쉼표 뒤에 오는지는 닫을 때 안다
      else brackets.push({ first: params.length + (from >= 0 ? 1 : 0), inParam: from >= 0 });
    } else if (c === ']') {
      const { first, inParam } = brackets.pop() ?? { first: 0, inParam: false };
      if (/^\s*\.\.\./.test(label.slice(i + 1))) {
        const last = params.length - (from >= 0 ? 0 : 1);
        if (last >= first) repeat = [first, last];
        i = label.indexOf('...', i) + 2;
      } else if (inParam && from >= 0 && params.length >= first) closed = true;
    } else if (/[A-Za-z_@$]/.test(c)) {
      let e = i + 1;
      while (e < label.length && /[\w$@.]/.test(label[e]) && !label.startsWith('...', e)) e++;
      const w = label.slice(i, e);
      if (SEPARATORS.has(w) && !inChoice(label, i)) {
        flush();
        word = w;
        // `[chars FROM] str`: 이 단어를 쓰지 않으면 뒤의 인자가 첫 인자
        if (brackets.length === 1 && /^\s*\]/.test(label.slice(e))) {
          if (params.length <= 1 && !optionalUntil) optionalUntil = { word: w, param: params.length };
          i = e - 1;
          continue;
        }
      }
      extend(i, e);
      i = e - 1;
    } else if (c === '.' && label.startsWith('...', i)) {
      // `expr ...`, `, ...n`
      if (from < 0) extend(i, i + 3);
      i += 2;
      if (label[i + 1] === 'n') i++;
    } else if (/[^\s{}|\]]/.test(c)) {
      extend(i, i + 1);
    }
  }
  flush();
  return { label, params, repeat, optionalUntil };
};

/** `{VALUE | ':'}`, `{START | END}` 처럼 고르는 값인지 (인자를 나누는 단어가 아니다) */
const inChoice = (label: string, at: number): boolean => {
  let depth = 0;
  for (let i = at - 1; i >= 0; i--) {
    if (label[i] === '}') depth++;
    else if (label[i] === '{') {
      if (depth-- === 0) return label.slice(i + 1, label.indexOf('}', at)).includes('|');
    } else if (label[i] === '(' || label[i] === ',') return false;
  }
  return false;
};

/** 입력한 인자: 나눈 쉼표와 단어의 순서 */
export interface TypedCall {
  /** 커서 앞에 나온 `,` 와 단어 (대문자) */
  before: string[];
  /** 커서 뒤까지 포함한 전체 */
  all: string[];
}

/** 그 모양에서 지금 몇 번째 인자인지. 맞지 않으면 fits 가 false */
export const activeParam = (form: ParsedForm, call: TypedCall): { index: number; fits: boolean } => {
  const { params, repeat, optionalUntil } = form;
  let fits = params.length > 0 || call.all.length === 0;
  let at = 0;
  if (optionalUntil && !call.all.includes(optionalUntil.word)) at = optionalUntil.param;
  const words = new Set(params.map((p) => p.word));
  // 커서 뒤에 쓴 것도 모양에 있어야 맞는 모양이다
  if (call.all.some((s) => s !== ',' && !words.has(s))) fits = false;
  for (const s of call.before) {
    if (s === ',') {
      if (repeat && at === repeat[1]) {
        at = repeat[0];
        continue;
      }
      const next = params.findIndex((p, i) => i > at && p.word === '');
      if (next < 0) {
        if (repeat && at >= repeat[0]) at = repeat[0];
        else return { index: -1, fits: false };
      } else at = next;
    } else if (words.has(s)) {
      const next = params.findIndex((p, i) => i > at && p.word === s);
      if (next >= 0) at = next;
      else if (params[at]?.word !== s) fits = false;
    }
  }
  if (!repeat && call.all.filter((s) => s === ',').length > params.filter((p) => p.word === '').length) fits = false;
  return { index: at < params.length ? at : -1, fits };
};

// ---------------------------------------------------------------- 입력한 글에서 호출 찾기

/** 이 단어 바로 뒤의 `이름(` 은 함수 호출이다 (그 밖의 이름 뒤에 오면 컬럼의 형이나 별칭의 컬럼 목록) */
const BEFORE_CALL = new Set(
  (
    'SELECT DISTINCT ALL TOP UNIQUE WHERE AND OR NOT XOR ON HAVING BY WHEN THEN ELSE CASE BETWEEN LIKE ILIKE REGEXP RLIKE IN IS SET VALUES VALUE RETURN ' +
    'RETURNING FROM JOIN APPLY LATERAL USING LIMIT OFFSET FETCH DIV MOD ESCAPE FOR DEFAULT CALL EXEC EXECUTE BEGIN IF ELSIF ELSEIF WHILE UNTIL ' +
    'DO PRINT OUTPUT PASSING SEPARATOR KEEP SIMILAR TO PLACING INTERVAL ANY SOME EXISTS PRIOR CONNECT START WITH ROWS RANGE CHECK BINARY FILTER LEADING TRAILING BOTH COLLATE'
  ).split(' '),
);
const NOT_AFTER = new Set(['WITH', 'INTO', 'TABLE', 'UPDATE']);

const upper = (t: SqlToken | undefined) => (t?.type === 'word' ? t.text.toUpperCase() : '');
const punct = (t: SqlToken | undefined, s: string) => t?.type === 'punct' && t.text === s;

/** 여는 괄호 뒤가 서브쿼리인지 */
const opensQuery = (tokens: SqlToken[], open: number) => ['SELECT', 'WITH'].includes(upper(tokens[open + 1]));

/**
 * i 번째 토큰이 내장 함수 이름으로 쓰였으면 그 함수.
 * `CREATE TABLE t (a CHAR(10))`, `CAST(x AS CHAR(10))` 의 형, `INSERT INTO t VALUES (`, `INSERT INTO log (`, `pkg.trim(` 은 아니다
 */
export const builtinAt = (tokens: SqlToken[], i: number, set: BuiltinSet): Builtin | null => {
  const t = tokens[i];
  if (t?.type !== 'word') return null;
  // `@@ROWCOUNT`: 토큰은 `@`, `@`, 이름
  if (set.kind === 'mssql' && punct(tokens[i - 1], '@') && punct(tokens[i - 2], '@') && tokens[i - 1].end === t.start) return set.byName.get(`@@${upper(t)}`) ?? null;
  const prev = tokens[i - 1];
  if (punct(prev, '.') || punct(prev, '@') || punct(prev, ':') || punct(prev, '#')) return null;
  const f = set.byName.get(upper(t));
  if (!f) return null;
  const called = punct(tokens[i + 1], '(');
  if (f.nocall) return upper(prev) === 'DENSE_RANK' || punct(tokens[i + 1], '.') ? f : null;
  // 괄호 없이 쓰는 함수도 별칭 자리(`x AS user`)나 한정자(`user.id`)면 아니다
  if (!called) return f.bare && !punct(tokens[i + 1], '.') && upper(prev) !== 'AS' ? f : null;
  if (f.name === 'VALUES') {
    // MySQL 의 VALUES(col) 은 ON DUPLICATE KEY UPDATE 에만 쓴다
    for (let k = i - 1; k >= 1; k--) if (upper(tokens[k]) === 'KEY' && upper(tokens[k - 1]) === 'DUPLICATE') return f;
    return null;
  }
  if (prev?.type === 'word' && (NOT_AFTER.has(upper(prev)) || !BEFORE_CALL.has(upper(prev)))) return null;
  if (prev?.type === 'quoted') return null;
  return f;
};

/** 주석과, 낱말 나누기가 모르는 문자열을 같은 길이의 빈칸·글자로 바꾼다 (위치가 어긋나지 않게) */
export const maskSql = (sql: string, kind: DatabaseKind): string => {
  if (kind === 'postgres') {
    return sql.replace(/'(?:[^']|'')*'|--[^\n]*|\$([A-Za-z_]\w*)?\$[\s\S]*?\$\1\$/g, (m) => (m[0] === '$' ? `'${'x'.repeat(m.length - 2)}'` : m));
  }
  if (kind === 'mysql') {
    return sql.replace(/'(?:[^'\\]|''|\\[\s\S])*'|"(?:[^"\\]|""|\\[\s\S])*"|`[^`]*`|--[^\n]*|\/\*[\s\S]*?\*\/|#[^\n]*/g, (m) => {
      if (m[0] === '#') return ' '.repeat(m.length);
      // MySQL 의 큰따옴표는 문자열이다
      return m[0] === "'" || m[0] === '"' ? `'${'x'.repeat(m.length - 2)}'` : m;
    });
  }
  return sql;
};

export interface CallAt {
  fn: Builtin;
  call: TypedCall;
}

/** 커서(offset)를 감싼 가장 안쪽 내장 함수 호출. 사용자 함수나 서브쿼리 안이면 null */
export const callAt = (sql: string, offset: number, set: BuiltinSet): CallAt | null => {
  const tokens = tokenize(maskSql(sql, set.kind));
  // 커서 앞의 열린 괄호
  const stack: number[] = [];
  let count = 0;
  for (; count < tokens.length && tokens[count].start < offset; count++) {
    const t = tokens[count];
    // 주석 안의 커서: 낱말이 없으므로 여기까지 오지 않는다
    if (t.end > offset) continue;
    if (punct(t, '(')) stack.push(count);
    else if (punct(t, ')')) stack.pop();
    else if (punct(t, ';')) stack.length = 0;
  }
  while (stack.length) {
    const open = stack.pop()!;
    if (opensQuery(tokens, open)) return null;
    const name = tokens[open - 1];
    // `(a + b)` 처럼 묶기만 한 괄호는 바깥 호출의 인자
    if (!name || (name.type !== 'word' && name.type !== 'quoted')) continue;
    const fn = builtinAt(tokens, open - 1, set);
    if (fn) return { fn, call: typedCall(tokens, open, offset) };
    // `x IN (`, `AND (` 는 묶는 괄호. 그 밖의 이름은 사용자 함수나 형
    if (name.type === 'word' && !punct(tokens[open - 2], '.') && BEFORE_CALL.has(upper(name))) continue;
    return null;
  }
  return null;
};

const typedCall = (tokens: SqlToken[], open: number, offset: number): TypedCall => {
  const before: string[] = [];
  const all: string[] = [];
  let depth = 0;
  // `CASE ... END` 안의 단어는 인자를 나누지 않는다
  let cases = 0;
  for (let i = open + 1; i < tokens.length; i++) {
    const t = tokens[i];
    if (punct(t, ';')) break;
    if (punct(t, '(')) depth++;
    else if (punct(t, ')')) {
      if (depth-- === 0) break;
    } else if (depth === 0) {
      const w = upper(t);
      if (w === 'CASE') cases++;
      else if (w === 'END' && cases > 0) cases--;
      const s = punct(t, ',') ? ',' : cases === 0 && SEPARATORS.has(w) && i > open + 1 && !punct(tokens[i - 1], '.') && !punct(tokens[i - 1], ',') ? w : '';
      if (!s) continue;
      all.push(s);
      if (t.end <= offset) before.push(s);
    }
  }
  return { before, all };
};

export interface SignatureChoice {
  forms: ParsedForm[];
  /** 고른 모양 */
  active: number;
  /** 고른 모양의 인자 번호 (-1: 없음) */
  param: number;
}

/** 입력에 맞는 모양과 인자. preferred(사용자가 고른 모양)가 맞으면 그것, 맞는 것이 없으면 첫 모양 */
export const chooseForm = (fn: Builtin, call: TypedCall, preferred?: number): SignatureChoice | null => {
  const forms = (fn.forms ?? []).filter((f) => f.includes('(')).map(parseForm);
  if (!forms.length) return null;
  const tried = forms.map((f) => activeParam(f, call));
  const active = preferred !== undefined && tried[preferred]?.fits ? preferred : Math.max(tried.findIndex((r) => r.fits), 0);
  return { forms, active, param: tried[active].index };
};
