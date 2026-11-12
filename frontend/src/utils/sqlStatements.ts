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
   */
  plsql?: boolean;
  /**
   * T-SQL(MSSQL) 모드: `GO` 만 있는 줄은 배치 구분자다. `CREATE [OR ALTER] PROCEDURE|FUNCTION|TRIGGER|VIEW` 로
   * 시작하는 문장은 안의 `;` 로 나누지 않고 `GO` 줄이나 스크립트 끝에서 끝난다.
   */
  tsql?: boolean;
}

const TSQL_HEAD = /^(create\s+(or\s+alter\s+)?(procedure|proc|function|trigger|view)\b|alter\s+(procedure|proc|function|trigger|view)\b)/i;
const GO_LINE = /^[ \t]*go[ \t]*(\r?\n|$)/i;

const PLSQL_HEAD = /^(create\s+(or\s+replace\s+)?((non)?editionable\s+)?(procedure|function|package|trigger|type|library)\b|declare\b|begin\b)/i;

/**
 * 세미콜론 기준으로 SQL 스크립트를 문장 단위로 분리한다.
 * 문자열, 따옴표 식별자, 주석 안의 세미콜론은 무시하고 주석만 있는 조각은 제외한다.
 */
export const splitStatements = (sql: string, opts: SplitOptions = {}): SqlStatement[] => {
  const out: SqlStatement[] = [];
  let segStart = 0;
  let i = 0;
  let hasCode = false;
  /** 현재 문장이 PL/SQL 블록인지 (첫 코드 글자에서 판정) */
  let inBlock = false;
  /** i 가 줄의 시작인지 ('/' 종료 줄 판정용) */
  const atLineStart = (k: number) => k === 0 || sql[k - 1] === '\n';
  const markCode = (k: number) => {
    if (!hasCode && opts.plsql) inBlock = PLSQL_HEAD.test(sql.slice(k, k + 80));
    if (!hasCode && opts.tsql) inBlock = TSQL_HEAD.test(sql.slice(k, k + 80));
    hasCode = true;
  };

  const push = (end: number) => {
    const raw = sql.slice(segStart, end);
    const lead = raw.length - raw.trimStart().length;
    const text = raw.trim();
    if (text && hasCode) out.push({ text, start: segStart + lead, end: segStart + lead + text.length });
    hasCode = false;
    inBlock = false;
  };

  while (i < sql.length) {
    const c = sql[i];
    const n = sql[i + 1];
    const goLine = opts.tsql && atLineStart(i) ? GO_LINE.exec(sql.slice(i, i + 16)) : null;
    if (goLine) {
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
    } else if (c === ';' && !inBlock) {
      push(i);
      i++;
      segStart = i;
    } else {
      if (!/\s/.test(c)) markCode(i);
      i++;
    }
  }
  push(sql.length);
  return out;
};

/** 커서 오프셋이 속한(또는 가장 가까운 이전) 문장을 반환한다. */
export const statementAtOffset = (sql: string, offset: number, opts: SplitOptions = {}): SqlStatement | null => {
  const list = splitStatements(sql, opts);
  if (list.length === 0) return null;
  let best: SqlStatement | null = null;
  for (const s of list) {
    // 세미콜론 바로 뒤에 커서가 있어도 직전 문장으로 본다
    if (offset >= s.start && offset <= s.end + 1) return s;
    if (s.start <= offset) best = s;
  }
  return best ?? list[0];
};

const stripLeading = (sql: string): string =>
  sql.replace(/^(\s+|--[^\n]*\n?|\/\*[\s\S]*?\*\/)+/g, '');

/** 데이터/스키마를 변경하는 문장인지 */
export const isMutating = (sql: string): boolean =>
  /^(insert|update|delete|drop|alter|truncate|create|merge|replace|grant|revoke)\b/i.test(stripLeading(sql));

/** WHERE 없는 UPDATE / DELETE */
export const isUnboundedWrite = (sql: string): boolean => {
  const s = stripLeading(sql);
  return /^(update|delete)\b/i.test(s) && !/\bwhere\b/i.test(s);
};
