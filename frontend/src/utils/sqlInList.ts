/**
 * 그리드 값을 SQL IN 조건절의 값 목록으로 만든다 (복사용).
 *
 * 리터럴 규칙은 서버의 그리드 변경 SQL(crates/db-core/src/diff.rs `value_to_sql_literal`)과 맞춘다.
 * - 숫자는 그대로, 문자열은 '...' (안의 ' 는 ''), NULL 은 NULL
 * - 그 밖의 형식(날짜·시간, 불리언, 바이너리, JSON)은 DB 별 함수나 표기로 감싼다
 * - 컬럼이 여러 개면 행마다 값 묶음을 (a, b) 로 감싼다 → `(c1, c2) IN ((1, 'x'), (2, 'y'))`
 */
import type { DatabaseKind, DataValue } from '../types';
import { canonicalNumber } from './canonicalNumber';
import { textOf } from './dataValue';

/** 작은따옴표 문자열 리터럴. MySQL 은 \ 를 리터럴 밖 CHAR(92) 로 뺀다 (NO_BACKSLASH_ESCAPES 와 무관하게 같은 뜻) */
export const quoteString = (value: string, kind: DatabaseKind): string => {
  const plain = (s: string) => `'${s.replace(/'/g, "''")}'`;
  if (kind !== 'mysql' || !value.includes('\\')) return plain(value);
  const args: string[] = [];
  let rest = value;
  while (rest.length > 0) {
    const run = rest.length - rest.replace(/^\\+/, '').length;
    if (run > 0) {
      args.push(`CHAR(${Array(run).fill('92').join(', ')} USING utf8mb4)`);
      rest = rest.slice(run);
    } else {
      const end = rest.indexOf('\\');
      const cut = end < 0 ? rest.length : end;
      args.push(plain(rest.slice(0, cut)));
      rest = rest.slice(cut);
    }
  }
  return args.length === 1 ? args[0] : `CONCAT(${args.join(', ')})`;
};

const DATE = /^\d{4}-\d{2}-\d{2}$/;
const TIME = /^-?\d{1,3}:\d{2}:\d{2}(\.\d+)?$/;
const DATETIME = /^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(\.\d+)?$/;
const DATETIME_TZ = /^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(\.\d+)?\s?([+-]\d{2}(:?\d{2})?|Z)$/;

/** 날짜·시간 값: 세션 설정(NLS, DATEFORMAT 등)에 기대지 않도록 형식을 명시하는 함수로 감싼다 */
const dateTimeLiteral = (raw: string, kind: DatabaseKind): string => {
  const s = raw.trim();
  const q = quoteString(s, kind);
  const fraction = s.includes('.');
  if (DATE.test(s)) {
    switch (kind) {
      case 'oracle':
      case 'postgres':
        return `TO_DATE(${q}, 'YYYY-MM-DD')`;
      case 'mysql':
        return `STR_TO_DATE(${q}, '%Y-%m-%d')`;
      case 'mssql':
        return `CONVERT(DATE, ${q}, 23)`;
      default:
        return q;
    }
  }
  if (DATETIME.test(s)) {
    switch (kind) {
      case 'oracle':
        return `TO_TIMESTAMP(${q}, 'YYYY-MM-DD HH24:MI:SS${fraction ? '.FF' : ''}')`;
      case 'postgres':
        return `CAST(${q} AS TIMESTAMP)`;
      case 'mysql':
        return `STR_TO_DATE(${q}, '%Y-%m-%d %H:%i:%s${fraction ? '.%f' : ''}')`;
      case 'mssql':
        return `CONVERT(DATETIME2, ${q}, 121)`;
      default:
        return q;
    }
  }
  if (DATETIME_TZ.test(s)) {
    switch (kind) {
      case 'oracle':
        return `TO_TIMESTAMP_TZ(${q}, 'YYYY-MM-DD HH24:MI:SS${fraction ? '.FF' : ''} TZH:TZM')`;
      case 'postgres':
        return `CAST(${q} AS TIMESTAMPTZ)`;
      case 'mssql':
        return `CAST(${q} AS DATETIMEOFFSET)`;
      default:
        return q;
    }
  }
  if (TIME.test(s)) {
    switch (kind) {
      case 'postgres':
      case 'mysql':
      case 'mssql':
        return `CAST(${q} AS TIME)`;
      default:
        return q; // Oracle 에는 시간 전용 형식이 없다
    }
  }
  return q;
};

/** 바이너리 값 (서버가 바이트 배열로 보낸다) → 16진수 */
const hexOf = (v: unknown): string => {
  const bytes = Array.isArray(v) ? (v as number[]) : [];
  return bytes.map((b) => (b & 0xff).toString(16).padStart(2, '0')).join('').toUpperCase();
};

/** 지수 없이 적은 숫자를 DB 가 반올림 없이 십진수로 읽는지 (crates/db-core/src/literal.rs `fits_decimal` 과 같은 규칙) */
const fitsDecimal = (plain: string, kind: DatabaseKind): boolean => {
  const [i, frac = ''] = plain.replace('-', '').split('.');
  const int = i.replace(/^0+/, '');
  switch (kind) {
    case 'mysql':
      return int.length + frac.length <= 65 && frac.length <= 30;
    case 'mssql':
      return int.length + frac.length <= 38;
    case 'oracle':
      return int.length <= 126 && (int !== '' || frac.length - frac.replace(/^0+/, '').length < 130);
    default:
      return true;
  }
};

/** 배정밀도의 가장 작은 정규 수. 이보다 작으면 비정규 수다 */
const MIN_NORMAL = 2.2250738585072014e-308;

/**
 * 숫자 리터럴. 지수 표기는 MySQL 과 SQL Server 에서 실수라서 DECIMAL 값을 근삿값으로 바꾼다. 십진수로 적으면 DB 가 값을 바꾸거나
 * (MySQL 1e300 → 1e65) 거부하는 값에만 쓴다 (서버의 `number_literal` 과 같은 규칙)
 */
export const numberLiteral = (value: DataValue, kind: DatabaseKind): string => {
  const n = Number(value.value);
  if (value.exact === undefined && Object.is(n, -0)) {
    return kind === 'mysql' || kind === 'mssql' ? '-0e0' : kind === 'postgres' ? "CAST('-0' AS DOUBLE PRECISION)" : '0';
  }
  // SQLite 의 무한대 (서버의 `number_literal` 과 같다)
  if (kind === 'sqlite' && value.exact === undefined && Math.abs(n) === Infinity) return n > 0 ? '9e999' : '-9e999';
  const text = (value.exact ?? String(value.value)).replace('e+', 'e');
  const plain = canonicalNumber(text);
  if (plain === null || !/e/i.test(text)) {
    if (value.exact !== undefined || plain === null || fitsDecimal(plain, kind)) return text;
  } else if (!/e/.test(plain) && fitsDecimal(plain, kind)) {
    // 값은 같고 0 이 길게 이어지지 않게 적는다 (PostgreSQL 과 SQLite 는 지수 표기도 정확히 읽는다)
    return plain.length > 60 && (kind === 'postgres' || kind === 'sqlite') ? text : plain;
  }
  if (kind === 'oracle') return `${text}d`;
  // SQL Server 는 비정규 수를 리터럴에서 읽으면 0 으로 바꾸지만 계산 결과로는 저장한다
  if (kind === 'mssql' && n !== 0 && Math.abs(n) < MIN_NORMAL) return `(${n * 2 ** 100} * 7.888609052210118e-31)`;
  return text;
};

/** 가장 큰 32비트 실수 */
const FLT_MAX = 3.4028234663852886e38;

/** 32비트 실수 컬럼의 값(가장 짧은 표기)을 MySQL 이 비교하는 배정밀도 값으로. 32비트에 담기지 않으면 그대로 */
export const widenFloat = (n: number): number => (Number.isFinite(Math.fround(n)) ? Math.fround(n) : n);

/**
 * MySQL FLOAT 컬럼의 숫자. MySQL 은 FLOAT 를 배정밀도로 넓혀 비교하므로 조건(key)에는 넓힌 값을 쓴다: 0.1 인 행은 = 0.1 로 찾지 못하고,
 * 넓힌 값은 그 32비트 값과만 같다. 저장할 때는 짧은 표기를 쓰되, 가장 큰 값의 표기 3.4028235e38 은 범위를 넘는다고 거부하므로 넓힌다
 */
export const mysqlFloat = (n: number, key: boolean): number => (key || Math.abs(n) > FLT_MAX ? widenFloat(n) : n);

/** Oracle 실수 컬럼의 NaN 과 무한대 (서버가 글자로 보낸다) */
const ORACLE_SPECIAL: Record<string, string> = { NaN: 'NAN', Infinity: 'INFINITY', '-Infinity': 'INFINITY' };

/**
 * 리터럴을 쓰는 자리. key: 행을 찾는 조건(=, IN), rows: 여러 행의 값을 한 표로 묶는 MERGE 의 원본.
 * rows 에서는 한 컬럼의 값이 모두 같은 형식이 되므로 실수 컬럼의 값을 그 형식으로 적는다 (십진수로 묶이면 자릿수를 잃는다)
 */
export type LiteralUse = 'value' | 'key' | 'rows';

const numberFor = (value: DataValue, kind: DatabaseKind, type: string, use: LiteralUse): string => {
  const n = Number(value.value);
  const exponent = () => (Object.is(n, -0) ? '-0e0' : n.toExponential().replace('e+', 'e'));
  switch (kind) {
    case 'postgres':
      // PostgreSQL 은 REAL 컬럼을 숫자 리터럴과 비교하면 배정밀도로 넓힌다 (0.1 인 행을 = 0.1 로 찾지 못한다)
      if (type === 'float4') return Object.is(n, -0) ? "CAST('-0' AS REAL)" : `CAST(${String(value.value)} AS REAL)`;
      break;
    case 'mysql':
      if (type === 'float') return numberLiteral({ type: 'Float', value: mysqlFloat(n, use === 'key') }, kind);
      break;
    case 'mssql': {
      const lit = numberLiteral(value, kind);
      const plain = !/e/i.test(lit);
      // 지수 리터럴은 FLOAT 라서 REAL 컬럼을 배정밀도로 넓혀 비교한다
      if (type === 'float4' && (use === 'rows' || !plain)) return `CAST(${use === 'rows' && plain ? exponent() : lit} AS REAL)`;
      if (type === 'float8' && use === 'rows' && plain) return exponent();
      return lit;
    }
    case 'oracle':
      if (use === 'rows' && type === 'binary_float') return `${exponent()}f`;
      if (use === 'rows' && type === 'binary_double') return `${exponent()}d`;
      break;
  }
  return numberLiteral(value, kind);
};

/**
 * 셀 값 하나를 SQL 리터럴로.
 * rawType 은 컬럼의 DB 형식 이름 (PostgreSQL jsonb, MySQL json, 32비트 실수를 구분하는 데 쓴다)
 */
export const sqlLiteral = (value: DataValue, kind: DatabaseKind, rawType = '', use: LiteralUse = 'value'): string => {
  if (value.type === 'Null' || value.value === undefined || value.value === null) return 'NULL';
  switch (value.type) {
    case 'Int':
    case 'Float':
      return numberFor(value, kind, rawType.toLowerCase(), use);
    case 'Bool':
      if (kind === 'oracle' || kind === 'mssql') return value.value ? '1' : '0';
      return value.value ? 'TRUE' : 'FALSE';
    case 'Text':
      if (kind === 'oracle' && /^BINARY_(FLOAT|DOUBLE)$/i.test(rawType) && value.value in ORACLE_SPECIAL) {
        return `${value.value.startsWith('-') ? '-' : ''}${rawType.toUpperCase()}_${ORACLE_SPECIAL[value.value]}`;
      }
      return kind === 'mssql' ? `N'${String(value.value).replace(/'/g, "''")}'` : quoteString(String(value.value), kind);
    case 'Json': {
      const q = quoteString(textOf(value), kind);
      const type = rawType.toLowerCase();
      if (kind === 'postgres' && type.includes('jsonb')) return `CAST(${q} AS JSONB)`;
      if (kind === 'mysql' && type.includes('json')) return `CAST(${q} AS JSON)`;
      return q;
    }
    case 'DateTime':
      return dateTimeLiteral(String(value.value), kind);
    case 'Bytes': {
      const hex = hexOf(value.value);
      switch (kind) {
        case 'oracle':
          return `HEXTORAW('${hex}')`;
        case 'mssql':
          return `0x${hex}`;
        case 'postgres':
          return `DECODE('${hex}', 'hex')`;
        default:
          return `X'${hex}'`;
      }
    }
    default:
      return quoteString(textOf(value), kind);
  }
};

/** Oracle 은 IN 목록 하나에 1000개까지만 넣을 수 있다 (ORA-01795) */
export const ORACLE_IN_LIMIT = 1000;

/**
 * 행 × 컬럼 값을 IN 목록으로. 컬럼이 하나면 `a, b, c`, 여럿이면 `(a, 1), (b, 2)`.
 * 같은 값(묶음)은 한 번만 넣는다 (처음 나온 순서 유지).
 * Oracle 에서 1000개를 넘고 컬럼 이름(colNames)을 알면 목록만으로는 쓸 수 없으므로
 * 컬럼 이름을 포함한 조건 전체를 1000개씩 나눠 만든다: `("C" IN (…) OR "C" IN (…))`.
 */
export const toSqlInList = (rows: DataValue[][], kind: DatabaseKind, rawTypes: string[] = [], colNames?: string[]): string => {
  const multi = (rows[0]?.length ?? 0) > 1;
  const seen = new Set<string>();
  const items: string[] = [];
  for (const row of rows) {
    const lits = row.map((v, i) => sqlLiteral(v, kind, rawTypes[i], 'key'));
    const item = multi ? `(${lits.join(', ')})` : lits[0];
    if (item === undefined || seen.has(item)) continue;
    seen.add(item);
    items.push(item);
  }
  if (kind === 'oracle' && items.length > ORACLE_IN_LIMIT && colNames && colNames.length > 0) {
    const ident = (n: string) => `"${n.replace(/"/g, '""')}"`;
    const lhs = colNames.length > 1 ? `(${colNames.map(ident).join(', ')})` : ident(colNames[0]);
    const parts: string[] = [];
    for (let i = 0; i < items.length; i += ORACLE_IN_LIMIT) {
      parts.push(`${lhs} IN (${items.slice(i, i + ORACLE_IN_LIMIT).join(', ')})`);
    }
    return `(${parts.join('\n OR ')})`;
  }
  return items.join(', ');
};
