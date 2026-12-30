import type { SqlToken } from './sqlAliases';
import type { SplitOptions } from './sqlStatements';

const COMMON =
  'YEAR YY YYYY QUARTER QQ Q MONTH MM M DAY DD D WEEK WK WW HOUR HH MINUTE MI N SECOND SS S MILLISECOND MS';
const set = (s: string): ReadonlySet<string> => new Set(`${COMMON} ${s}`.trim().split(' '));

/**
 * SQL Server 날짜 함수별 첫째 인수에 쓰는 날짜 부분 (대문자). Microsoft Learn 의 함수별 datepart 표를 따른다.
 * DATEPART 의 w 와 DATEDIFF_BIG 의 weekday·dw·w 는 문서 표에 없지만 서버가 받는다 (SQL Server 2025 에서 확인).
 * 서버 검사의 `MSSQL_DATEPARTS`(crates/db-server/src/validate.rs)와 같게 유지한다
 */
const MSSQL_DATEPARTS: ReadonlyMap<string, ReadonlySet<string>> = new Map([
  ['DATEADD', set('DAYOFYEAR DY Y WEEKDAY DW W MICROSECOND MCS NANOSECOND NS')],
  ['DATEDIFF', set('DAYOFYEAR DY Y WEEKDAY DW W MICROSECOND MCS NANOSECOND NS')],
  ['DATEDIFF_BIG', set('DAYOFYEAR DY Y WEEKDAY DW W MICROSECOND MCS NANOSECOND NS')],
  ['DATENAME', set('DAYOFYEAR DY Y WEEKDAY DW W MICROSECOND MCS NANOSECOND NS TZOFFSET TZ ISO_WEEK ISOWK ISOWW')],
  ['DATEPART', set('DAYOFYEAR DY Y WEEKDAY DW W MICROSECOND MCS NANOSECOND NS TZOFFSET TZ ISO_WEEK ISOWK ISOWW')],
  ['DATETRUNC', set('DAYOFYEAR DY Y MICROSECOND MCS ISO_WEEK ISOWK ISOWW')],
  ['DATE_BUCKET', set('')],
]);

/**
 * i 번째 토큰이 SQL Server 날짜 함수의 날짜 부분인지 (`DATEADD(day, 1, x)` 의 day). 컬럼 이름이 아니라 키워드다.
 * `dbo.DATEADD(...)`, `[day]`, `t.day` 는 아니다. SQL Server 문장에서만 부른다
 */
export const isMssqlDatepart = (tokens: SqlToken[], i: number): boolean => isFirstArgument(tokens, i, MSSQL_DATEPARTS);

/** i 번째 토큰이 names 의 함수가 첫째 인수로 받는 이름인지 (따옴표·한정자 없이 이름 하나만 쓴 것) */
const isFirstArgument = (tokens: SqlToken[], i: number, names: ReadonlyMap<string, ReadonlySet<string>>): boolean => {
  const [part, open, fn] = [tokens[i], tokens[i - 1], tokens[i - 2]];
  if (part?.type !== 'word' || open?.text !== '(' || fn?.type !== 'word' || tokens[i - 3]?.text === '.') return false;
  if (tokens[i + 1]?.text !== ',' && tokens[i + 1]?.text !== ')') return false;
  return !!names.get(fn.text.toUpperCase())?.has(part.text.toUpperCase());
};

const MYSQL_UNITS: ReadonlySet<string> = new Set(
  `MICROSECOND SECOND MINUTE HOUR DAY WEEK MONTH QUARTER YEAR SQL_TSI_SECOND SQL_TSI_MINUTE SQL_TSI_HOUR SQL_TSI_DAY
  SQL_TSI_WEEK SQL_TSI_MONTH SQL_TSI_QUARTER SQL_TSI_YEAR`.split(/\s+/),
);

/**
 * MySQL 날짜 함수별 첫째 인수에 쓰는 단위와 날짜 형식 (대문자). MySQL 26.10 에서 모든 조합을 실행해 확인했다.
 * 서버 검사의 `MYSQL_DATEPARTS`(crates/db-server/src/validate.rs)와 같게 유지한다
 */
const MYSQL_DATEPARTS: ReadonlyMap<string, ReadonlySet<string>> = new Map([
  ['TIMESTAMPDIFF', MYSQL_UNITS],
  ['TIMESTAMPADD', MYSQL_UNITS],
  ['GET_FORMAT', new Set(['DATE', 'TIME', 'DATETIME', 'TIMESTAMP'])],
]);

/** `INTERVAL 식 단위` 와 `EXTRACT(단위 FROM 식)` 의 단위: 복합 단위도 받는다 */
const MYSQL_INTERVAL_UNITS: ReadonlySet<string> = new Set([
  ...MYSQL_UNITS,
  ...`SECOND_MICROSECOND MINUTE_MICROSECOND MINUTE_SECOND HOUR_MICROSECOND HOUR_SECOND HOUR_MINUTE DAY_MICROSECOND
  DAY_SECOND DAY_MINUTE DAY_HOUR YEAR_MONTH`.split(/\s+/),
]);

/** 바로 뒤에 식이 이어지는 단어: 그 뒤의 이름은 단위가 아니라 식의 일부다 (`INTERVAL CASE WHEN x THEN day ...`) */
const EXPECTS_OPERAND = new Set([
  'INTERVAL', 'CASE', 'WHEN', 'THEN', 'ELSE', 'AND', 'OR', 'XOR', 'NOT', 'DIV', 'MOD', 'LIKE', 'REGEXP', 'RLIKE', 'BETWEEN', 'IN', 'IS',
  'BINARY', 'COLLATE', 'ESCAPE', 'AS',
]);
/** 식 안에 올 수 없는 단어: 여기까지 INTERVAL 이 없으면 단위 자리가 아니다 */
const CLAUSES = new Set(['SELECT', 'FROM', 'WHERE', 'GROUP', 'ORDER', 'BY', 'HAVING', 'LIMIT', 'ON', 'SET', 'VALUES', 'AS', 'UNION']);

const upper = (t: SqlToken | undefined) => (t?.type === 'word' ? t.text.toUpperCase() : '');
const isPunct = (t: SqlToken | undefined, text: string) => t?.type === 'punct' && t.text === text;

/** i 번째 토큰이 `INTERVAL 식 단위` 의 단위 자리인지 (INTERVAL 뒤 같은 괄호 깊이에서 식이 끝난 다음 첫 단위) */
const isIntervalUnit = (tokens: SqlToken[], i: number): boolean => {
  const endsOperand = (k: number) => {
    const t = tokens[k];
    return !!t && (t.type === 'punct' ? t.text === ')' : !EXPECTS_OPERAND.has(upper(t)));
  };
  const isUnit = (k: number) => MYSQL_INTERVAL_UNITS.has(upper(tokens[k])) && endsOperand(k - 1) && !isPunct(tokens[k + 1], '.') && !isPunct(tokens[k + 1], '(');
  if (!isUnit(i)) return false;
  let list = false; // 바로 앞 괄호가 쉼표가 든 목록인지: `INTERVAL(1, 2) day` 는 함수 호출이다
  for (let k = i - 1; k >= 0; k--) {
    const t = tokens[k];
    if (isPunct(t, ')')) {
      list = false;
      let depth = 1;
      while (depth > 0 && --k >= 0) {
        if (isPunct(tokens[k], ')')) depth++;
        else if (isPunct(tokens[k], '(')) depth--;
        else if (depth === 1 && isPunct(tokens[k], ',')) list = true;
      }
      continue;
    }
    if (upper(t) === 'INTERVAL') return !isPunct(tokens[k - 1], '.') && !list;
    if (isPunct(t, '(') || isPunct(t, ',') || isPunct(t, ';') || CLAUSES.has(upper(t)) || isUnit(k)) return false;
    list = false;
  }
  return false;
};

/**
 * i 번째 토큰이 MySQL 날짜 단위인지: `TIMESTAMPDIFF(DAY, a, b)`, `GET_FORMAT(DATE, 'ISO')`, `EXTRACT(DAY FROM x)`,
 * `x + INTERVAL 1 DAY`. 컬럼 이름이 아니라 키워드다. MySQL 문장에서만 부른다
 */
export const isMysqlDatepart = (tokens: SqlToken[], i: number): boolean => {
  if (isFirstArgument(tokens, i, MYSQL_DATEPARTS)) return true;
  if (!MYSQL_INTERVAL_UNITS.has(upper(tokens[i]))) return false;
  const extract = isPunct(tokens[i - 1], '(') && upper(tokens[i - 2]) === 'EXTRACT' && !isPunct(tokens[i - 3], '.') && upper(tokens[i + 1]) === 'FROM';
  return extract || isIntervalUnit(tokens, i);
};

const ORACLE_EXTRACT_UNITS: ReadonlySet<string> = new Set(
  'YEAR MONTH DAY HOUR MINUTE SECOND TIMEZONE_HOUR TIMEZONE_MINUTE TIMEZONE_REGION TIMEZONE_ABBR'.split(' '),
);
const ORACLE_INTERVAL_UNITS: ReadonlySet<string> = new Set(['YEAR', 'MONTH', 'DAY', 'HOUR', 'MINUTE', 'SECOND']);

/** 26ai 날짜 함수(DATEADD, DATEDIFF, TIMESTAMPDIFF)의 단위 */
const ORACLE_TIME_UNITS = 'YEAR MONTH DAY WEEK QUARTER HOUR MINUTE SECOND MILLISECOND MICROSECOND NANOSECOND';

/**
 * Oracle 함수에서 컬럼이 아니라 키워드인 인수: [몇째 인수 (0 부터), 받는 이름 (대문자)].
 * 서버 검사의 `KEYWORD_ARGS`(crates/db-server/src/oracle_syntax.rs)와 같게 유지한다
 */
const ORACLE_KEYWORD_ARGS: ReadonlyMap<string, readonly [number, ReadonlySet<string>][]> = new Map(
  (
    [
      ['VECTOR_DISTANCE', [[2, 'COSINE DOT EUCLIDEAN L2 EUCLIDEAN_SQUARED L2_SQUARED HAMMING MANHATTAN L1 JACCARD']]],
      [
        'TO_VECTOR',
        [
          [2, 'FLOAT32 FLOAT64 INT8 BINARY'],
          [3, 'DENSE SPARSE'],
        ],
      ],
      ['TIME_BUCKET', [[3, 'START END']]],
      [
        'FUZZY_MATCH',
        [
          [0, 'LEVENSHTEIN DAMERAU_LEVENSHTEIN JARO_WINKLER BIGRAM TRIGRAM WHOLE_WORD_MATCH LONGEST_COMMON_SUBSTRING'],
          [3, 'UNSCALED RELATE_TO_SHORTER EDIT_TOLERANCE'],
        ],
      ],
      ['PHONIC_ENCODE', [[0, 'DOUBLE_METAPHONE DOUBLE_METAPHONE_ALT']]],
      ['DATEADD', [[0, ORACLE_TIME_UNITS]]],
      ['DATEDIFF', [[0, ORACLE_TIME_UNITS]]],
      ['TIMESTAMPDIFF', [[0, ORACLE_TIME_UNITS]]],
    ] as [string, [number, string][]][]
  ).map(([fn, args]) => [fn, args.map(([n, names]) => [n, new Set(names.split(' '))] as const)] as [string, [number, ReadonlySet<string>][]]),
);

const ORACLE_ARGUMENT_WORDS: ReadonlySet<string> = new Set([...ORACLE_KEYWORD_ARGS.values()].flatMap((args) => args.flatMap(([, names]) => [...names])));

/** i 가 `x (6)` 의 `)` 면 x 의 번호, 아니면 i */
const beforePrecision = (tokens: SqlToken[], i: number): number =>
  isPunct(tokens[i], ')') && tokens[i - 1]?.type === 'number' && isPunct(tokens[i - 2], '(') ? i - 3 : i;

/**
 * i 번째 토큰이 Oracle 구간의 단위인지: `INTERVAL '1' DAY(3) TO SECOND`, `(a - b) DAY(9) TO SECOND(0)`,
 * `CAST(x AS INTERVAL DAY TO SECOND)`. `(a - b) day` 처럼 TO 가 없으면 별칭이다
 */
const isOracleIntervalUnit = (tokens: SqlToken[], i: number): boolean => {
  const isUnit = (k: number) => ORACLE_INTERVAL_UNITS.has(upper(tokens[k]));
  if (!isUnit(i)) return false;
  // `앞 단위 [(n)] TO 뒤 단위` 에서 앞 단위의 번호 (i 가 그 둘 중 하나가 아니면 null)
  const next = isPunct(tokens[i + 1], '(') && beforePrecision(tokens, i + 3) === i ? i + 4 : i + 1;
  const back = upper(tokens[i - 1]) === 'TO' ? beforePrecision(tokens, i - 2) : -1;
  const range = back >= 0 && isUnit(back) ? back : upper(tokens[next]) === 'TO' && isUnit(next + 1) ? i : null;
  const first = range ?? i;
  if (tokens[first - 1]?.type === 'string' && upper(tokens[first - 2]) === 'INTERVAL') return true;
  return range !== null && (isPunct(tokens[first - 1], ')') || (upper(tokens[first - 1]) === 'INTERVAL' && !isPunct(tokens[first - 2], '.')));
};

/** i 번째 토큰이 함수의 키워드 인수인지 (이름 하나만 쓴 인수) */
const isOracleKeywordArgument = (tokens: SqlToken[], i: number): boolean => {
  const name = upper(tokens[i]);
  if (!ORACLE_ARGUMENT_WORDS.has(name)) return false;
  if (!isPunct(tokens[i + 1], ',') && !isPunct(tokens[i + 1], ')')) return false;
  if (!isPunct(tokens[i - 1], ',') && !isPunct(tokens[i - 1], '(')) return false;
  let arg = 0;
  let depth = 0;
  for (let k = i - 1; k >= 0; k--) {
    if (isPunct(tokens[k], ')')) depth++;
    else if (isPunct(tokens[k], '(')) {
      if (depth-- > 0) continue;
      return !isPunct(tokens[k - 2], '.') && !!ORACLE_KEYWORD_ARGS.get(upper(tokens[k - 1]))?.some(([n, names]) => n === arg && names.has(name));
    } else if (depth === 0 && isPunct(tokens[k], ',')) arg++;
    else if (isPunct(tokens[k], ';')) return false;
  }
  return false;
};

/** i 번째 토큰이 절의 키워드인지: `KEEP (DENSE_RANK ...)`, `IS [NOT] NAN`, `WITH [ARRAY] WRAPPER`, `FOR UPDATE WAIT 5` */
const isOracleClauseWord = (tokens: SqlToken[], i: number): boolean => {
  const before = upper(tokens[i - 1]);
  switch (upper(tokens[i])) {
    case 'KEEP':
      return isPunct(tokens[i + 1], '(') && upper(tokens[i + 2]) === 'DENSE_RANK' && isPunct(tokens[i - 1], ')');
    case 'NAN':
    case 'INFINITE':
      return before === 'IS' || (before === 'NOT' && upper(tokens[i - 2]) === 'IS');
    case 'WRAPPER':
      return ['WITH', 'WITHOUT', 'ARRAY', 'CONDITIONAL', 'UNCONDITIONAL'].includes(before);
    case 'WAIT':
      return tokens[i + 1]?.type === 'number' && before === 'UPDATE' && upper(tokens[i - 2]) === 'FOR';
    default:
      return false;
  }
};

/**
 * i 번째 토큰이 컬럼 이름이 아니라 Oracle 키워드인지: `EXTRACT(DAY FROM x)`, 구간의 단위, `XMLELEMENT(emp, ...)` 의 태그 이름,
 * `VECTOR_DISTANCE(a, b, COSINE)` 같은 키워드 인수, `KEEP (DENSE_RANK ...)` 같은 절. Oracle 문장에서만 부른다
 */
export const isOracleDatepart = (tokens: SqlToken[], i: number): boolean => {
  if (tokens[i]?.type !== 'word') return false;
  const call = (fn: string, open: number) => isPunct(tokens[open], '(') && upper(tokens[open - 1]) === fn && !isPunct(tokens[open - 2], '.');
  if (call('EXTRACT', i - 1) && upper(tokens[i + 1]) === 'FROM' && ORACLE_EXTRACT_UNITS.has(upper(tokens[i]))) return true;
  if ((isPunct(tokens[i + 1], ',') || isPunct(tokens[i + 1], ')')) && (call('XMLELEMENT', i - 1) || (upper(tokens[i - 1]) === 'NAME' && call('XMLELEMENT', i - 2)))) return true;
  return isOracleIntervalUnit(tokens, i) || isOracleKeywordArgument(tokens, i) || isOracleClauseWord(tokens, i);
};

/** i 번째 토큰이 그 DB 의 날짜 부분(컬럼이 아닌 키워드)인지. 따로 보지 않는 DB 는 언제나 false */
export const isDatepart = (tokens: SqlToken[], i: number, opts: SplitOptions): boolean =>
  opts.tsql ? isMssqlDatepart(tokens, i) : opts.mysql ? isMysqlDatepart(tokens, i) : opts.plsql ? isOracleDatepart(tokens, i) : false;
