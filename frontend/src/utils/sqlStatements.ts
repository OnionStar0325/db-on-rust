export interface SqlStatement {
  text: string;
  /** 원문 내 시작 오프셋 (앞쪽 공백 제외) */
  start: number;
  /** 끝 오프셋 (exclusive) */
  end: number;
}

/**
 * 세미콜론 기준으로 SQL 스크립트를 문장 단위로 분리한다.
 * 문자열, 따옴표 식별자, 주석 안의 세미콜론은 무시하고 주석만 있는 조각은 제외한다.
 */
export const splitStatements = (sql: string): SqlStatement[] => {
  const out: SqlStatement[] = [];
  let segStart = 0;
  let i = 0;
  let hasCode = false;

  const push = (end: number) => {
    const raw = sql.slice(segStart, end);
    const lead = raw.length - raw.trimStart().length;
    const text = raw.trim();
    if (text && hasCode) out.push({ text, start: segStart + lead, end: segStart + lead + text.length });
    hasCode = false;
  };

  while (i < sql.length) {
    const c = sql[i];
    const n = sql[i + 1];
    if (c === '-' && n === '-') {
      while (i < sql.length && sql[i] !== '\n') i++;
    } else if (c === '/' && n === '*') {
      const close = sql.indexOf('*/', i + 2);
      i = close === -1 ? sql.length : close + 2;
    } else if (c === "'" || c === '"' || c === '`') {
      hasCode = true;
      i++;
      while (i < sql.length) {
        if (sql[i] === c) {
          if (sql[i + 1] === c) i += 2; // 이스케이프된 따옴표
          else break;
        } else i++;
      }
      i++;
    } else if (c === ';') {
      push(i);
      i++;
      segStart = i;
    } else {
      if (!/\s/.test(c)) hasCode = true;
      i++;
    }
  }
  push(sql.length);
  return out;
};

/** 커서 오프셋이 속한(또는 가장 가까운 이전) 문장을 반환한다. */
export const statementAtOffset = (sql: string, offset: number): SqlStatement | null => {
  const list = splitStatements(sql);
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
