import type { DatabaseKind } from '../types';
import { postJson } from './api';
import { qQuoteEnd } from './qQuote';

export interface SqlStatement {
  text: string;
  /** 원문 내 시작 오프셋 (앞쪽 공백 제외) */
  start: number;
  /** 끝 오프셋 (exclusive) */
  end: number;
}

export interface SplitOptions {
  /**
   * Oracle PL/SQL 모드: `CREATE [OR REPLACE] PROCEDURE|FUNCTION|PACKAGE|TRIGGER|TYPE ...`, `DECLARE`, `BEGIN` 으로
   * 시작하는 문장은 안의 `;` 로 나누지 않고 `/` 만 있는 줄(SQL*Plus 방식)이나 스크립트 끝에서 끝난다.
   * q 따옴표(`q'[It's; ok]'`) 안과 `WITH FUNCTION` 의 함수 본문에서도 나누지 않는다.
   * 서버 검사의 `statements`(crates/db-server/src/oracle_syntax.rs)와 같은 자리에서 나눈다
   */
  plsql?: boolean;
  /**
   * T-SQL(MSSQL) 모드: `GO` 만 있는 줄은 배치 구분자다. `CREATE [OR ALTER] PROCEDURE|FUNCTION|TRIGGER|VIEW` 로
   * 시작하는 문장은 안의 `;` 로 나누지 않고 `GO` 줄이나 스크립트 끝에서 끝난다.
   */
  tsql?: boolean;
  /** PostgreSQL 모드: `$$ ... $$`, `$tag$ ... $tag$` 본문 안의 `;` 로 나누지 않는다 (함수/DO 블록) */
  pg?: boolean;
  /**
   * MySQL 모드: `DELIMITER xx` 줄로 문장 구분자를 바꾼다 (줄 자체는 문장이 아님).
   * 프로시저/함수/트리거 본문(BEGIN ... END)의 `;` 를 문장 경계로 보지 않게 할 때 쓴다.
   */
  mysql?: boolean;
}

/** 접속 종류별 문장 분리 규칙 */
export const splitOptionsFor = (kind: string | null | undefined): SplitOptions => ({
  plsql: kind === 'oracle',
  tsql: kind === 'mssql',
  pg: kind === 'postgres',
  mysql: kind === 'mysql',
});

const DOLLAR_TAG = /^\$([A-Za-z_][A-Za-z0-9_]*)?\$/;
const DELIMITER_LINE = /^[ \t]*delimiter[ \t]+(\S+)[ \t]*(\r?\n|$)/i;

const TSQL_HEAD = /^(create\s+(or\s+alter\s+)?(procedure|proc|function|trigger|view)\b|alter\s+(procedure|proc|function|trigger|view)\b)/i;
const GO_LINE = /^[ \t]*go[ \t]*(\r?\n|$)/i;

const PLSQL_HEAD = /^(create\s+(or\s+replace\s+)?((non)?editionable\s+)?(procedure|function|package|trigger|type|library)\b|declare\b|begin\b)/i;
/** 함수를 함께 정의하는 조회: 본문이 `END [이름];` 로 끝나고 SELECT 가 나올 때까지 한 문장이다 */
const WITH_FUNCTION_HEAD = /^with\s+(function|procedure)\b/i;
const QUERY_HEAD = /^(select\b|with\b|\()/i;
const BLOCK_END = /(^|\s)end(\s+(?!(if|loop|case)\b)[\w$#]+)?\s*$/i;

/**
 * 세미콜론 기준으로 SQL 스크립트를 문장 단위로 분리한다.
 * 문자열, 따옴표 식별자, 주석 안의 세미콜론은 무시하고 주석만 있는 조각은 제외한다.
 */
export const splitStatements = (sql: string, opts: SplitOptions = {}): SqlStatement[] => {
  const out: SqlStatement[] = [];
  scanStatements(sql, opts, (s) => {
    out.push(s);
    return false;
  });
  return out;
};

/** 문장을 앞에서부터 하나씩 넘긴다. onStatement 가 true 를 돌려주면 멈춘다 */
const scanStatements = (sql: string, opts: SplitOptions, onStatement: (s: SqlStatement) => boolean): void => {
  let stopped = false;
  let segStart = 0;
  let i = 0;
  let hasCode = false;
  /** 현재 문장이 PL/SQL 블록인지 (첫 코드 글자에서 판정) */
  let inBlock = false;
  /** `WITH FUNCTION` 본문 안: 지금 조각(`;` 사이)의 시작. 본문이 아니면 -1 */
  let bodyPart = -1;
  /** 바로 앞 조각이 `END;` 로 끝났는지 */
  let bodyEnded = false;
  /** 현재 문장 구분자 (MySQL DELIMITER 로 바뀜) */
  let delim = ';';
  /** i 가 줄의 시작인지 ('/' 종료 줄 판정용) */
  const atLineStart = (k: number) => k === 0 || sql[k - 1] === '\n';
  const markCode = (k: number) => {
    if (!hasCode && opts.plsql) {
      const head = sql.slice(k, k + 80);
      inBlock = PLSQL_HEAD.test(head);
      if (WITH_FUNCTION_HEAD.test(head)) bodyPart = k;
    } else if (bodyEnded) {
      // 함수 정의가 끝난 뒤의 첫 단어: 조회면 다음 `;` 에서 문장이 끝난다
      bodyEnded = false;
      bodyPart = QUERY_HEAD.test(sql.slice(k, k + 8)) ? -1 : k;
    }
    if (!hasCode && opts.tsql) inBlock = TSQL_HEAD.test(sql.slice(k, k + 80));
    hasCode = true;
  };

  const push = (end: number) => {
    const raw = sql.slice(segStart, end);
    const lead = raw.length - raw.trimStart().length;
    const text = raw.trim();
    if (text && hasCode) stopped = onStatement({ text, start: segStart + lead, end: segStart + lead + text.length });
    hasCode = false;
    inBlock = false;
    bodyPart = -1;
    bodyEnded = false;
  };

  while (i < sql.length && !stopped) {
    const c = sql[i];
    const n = sql[i + 1];
    const goLine = opts.tsql && atLineStart(i) ? GO_LINE.exec(sql.slice(i, i + 16)) : null;
    const delimLine = opts.mysql && atLineStart(i) ? DELIMITER_LINE.exec(sql.slice(i, i + 64)) : null;
    const quoteEnd = opts.plsql && (c === 'q' || c === 'Q' || c === 'n' || c === 'N') ? qQuoteEnd(sql, i) : -1;
    const dollar = opts.pg && c === '$' ? DOLLAR_TAG.exec(sql.slice(i, i + 64)) : null;
    if (delimLine) {
      // MySQL 구분자 변경 줄 (줄 자체는 문장에 넣지 않음)
      push(i);
      delim = delimLine[1];
      i += delimLine[0].length;
      segStart = i;
    } else if (quoteEnd > 0) {
      markCode(i);
      i = quoteEnd;
    } else if (dollar) {
      // PostgreSQL 달러 인용 본문: 같은 태그가 다시 나올 때까지 건너뛴다
      markCode(i);
      const close = sql.indexOf(dollar[0], i + dollar[0].length);
      i = close === -1 ? sql.length : close + dollar[0].length;
    } else if (goLine) {
      // T-SQL 배치 구분자 줄 (줄 자체는 문장에 넣지 않음)
      push(i);
      i += goLine[0].length;
      segStart = i;
    } else if (c === '-' && n === '-') {
      while (i < sql.length && sql[i] !== '\n') i++;
    } else if (c === '/' && n === '*') {
      const close = sql.indexOf('*/', i + 2);
      i = close === -1 ? sql.length : close + 2;
    } else if (c === "'" || c === '"' || c === '`') {
      markCode(i);
      i++;
      while (i < sql.length) {
        if (sql[i] === c) {
          if (sql[i + 1] === c) i += 2; // 이스케이프된 따옴표
          else break;
        } else i++;
      }
      i++;
    } else if (c === '/' && opts.plsql && atLineStart(i) && /^\/[ \t]*(\r?\n|$)/.test(sql.slice(i, i + 8))) {
      // SQL*Plus 식 종료 줄: '/' 만 있는 줄 (줄 자체는 문장에 넣지 않음)
      push(i);
      i++;
      segStart = i;
    } else if (bodyPart >= 0 && c === ';') {
      bodyEnded = BLOCK_END.test(sql.slice(bodyPart, i));
      bodyPart = i + 1;
      i++;
    } else if (!inBlock && sql.startsWith(delim, i)) {
      push(i);
      i += delim.length;
      segStart = i;
    } else {
      if (!/\s/.test(c)) markCode(i);
      i++;
    }
  }
  if (!stopped) push(sql.length);
};

/** 커서 오프셋이 속한(또는 가장 가까운 이전) 문장을 반환한다. */
export const statementAtOffset = (sql: string, offset: number, opts: SplitOptions = {}): SqlStatement | null => {
  const key = `${!!opts.plsql}|${!!opts.tsql}|${!!opts.pg}|${!!opts.mysql}`;
  // 커서가 멈출 때마다 하이라이트·자동 완성·트리 동기화가 같은 자리를 묻는다: 같은 문장 안이면 다시 나누지 않는다.
  // 문장의 맨 앞(offset = start)은 바로 앞 문장에 속할 수 있으므로 제외한다
  if (last && last.key === key && last.sql === sql && offset > last.found.start && offset <= last.found.end + 1) return last.found;
  let first: SqlStatement | null = null;
  let best: SqlStatement | null = null;
  scanStatements(sql, opts, (s) => {
    first ??= s;
    // 세미콜론 바로 뒤에 커서가 있어도 직전 문장으로 본다. 커서를 지나친 뒤의 문장은 볼 필요가 없다
    if (s.start <= offset) best = s;
    return offset <= s.end + 1;
  });
  const found = best ?? first;
  last = found ? { sql, key, found } : null;
  return found;
};

/** 마지막으로 찾은 문장 */
let last: { sql: string; key: string; found: SqlStatement } | null = null;

const stripLeading = (sql: string): string =>
  sql.replace(/^(\s+|--[^\n]*\n?|\/\*[\s\S]*?\*\/)+/g, '');

/** 데이터/스키마를 변경하는 문장인지 */
export const isMutating = (sql: string): boolean =>
  /^(insert|update|delete|drop|alter|truncate|create|merge|replace|grant|revoke)\b/i.test(stripLeading(sql));

/**
 * 문장마다 조회가 아닌지(데이터·스키마·세션을 바꿀 수 있는지) 서버에 묻는다.
 * 읽기 전용 접속 차단과 같은 기준이다: WITH … DELETE, SELECT … INTO, EXEC/CALL, BEGIN … END 블록, SET/USE 등도 포함한다.
 * 서버에 물을 수 없으면 첫 단어로 판정한다 (isMutating).
 */
export const classifyWrites = async (kind: DatabaseKind, statements: string[]): Promise<boolean[]> => {
  try {
    const res = await postJson('/api/sql/classify', { kind, statements });
    if (res.ok) {
      const data: { writes?: boolean[] } = await res.json();
      if (Array.isArray(data.writes) && data.writes.length === statements.length) return data.writes;
    }
  } catch {
    // 아래 대체 판정
  }
  return statements.map(isMutating);
};

/** 행을 바꾸는 DML 인지 (반영된 레코드 수가 의미 있는 문장). DDL 은 제외 */
export const isDml = (sql: string): boolean => /^(insert|update|delete|merge|replace|upsert)\b/i.test(stripLeading(sql));

const ORACLE_DDL_OR_PLSQL =
  /^(create|alter|drop|truncate|rename|comment|grant|revoke|analyze|audit|noaudit|purge|flashback|associate|disassociate|administer|begin|declare|call|exec|execute)\b|^<</i;

/**
 * 취소할 수 없는 문장인지: Oracle 의 DDL 과 PL/SQL(익명 블록, CALL, EXEC).
 * DDL 은 스스로 커밋하고, PL/SQL 은 안에서 커밋하는지 미리 알 수 없어 취소해도 되돌리지 못할 수 있다.
 * `WITH FUNCTION ... SELECT` 는 조회다
 */
export const runsToCompletion = (kind: DatabaseKind, sql: string): boolean => kind === 'oracle' && ORACLE_DDL_OR_PLSQL.test(stripLeading(sql));

/** WHERE 없는 UPDATE / DELETE */
export const isUnboundedWrite = (sql: string): boolean => {
  const s = stripLeading(sql);
  return /^(update|delete)\b/i.test(s) && !/\bwhere\b/i.test(s);
};
