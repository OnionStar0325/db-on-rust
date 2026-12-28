const CLOSERS: Record<string, string> = { '[': ']', '{': '}', '(': ')', '<': '>' };
const WORD = /[\p{L}\p{N}_$#@]/u;
const HEAD = /n?q'/iy;

/**
 * i 에서 시작하는 Oracle q 따옴표 문자열(`q'[It's; ok]'`, `nq'!...!'`)의 끝(exclusive). 아니거나 닫는 짝이 없으면 -1.
 * 서버의 `plain_q_quotes`(crates/db-core/src/q_quote.rs)와 같게 유지한다. Oracle 문장에서만 부른다
 */
export const qQuoteEnd = (sql: string, i: number): number => {
  HEAD.lastIndex = i;
  const head = HEAD.exec(sql);
  if (!head || (i > 0 && WORD.test(sql[i - 1]))) return -1;
  const from = i + head[0].length;
  const open = String.fromCodePoint(sql.codePointAt(from) ?? 32);
  if (/\s/.test(open)) return -1;
  const close = sql.indexOf(`${CLOSERS[open] ?? open}'`, from + open.length);
  return close < 0 ? -1 : close + open.length + 1;
};

/**
 * q 따옴표를 같은 길이의 보통 문자열로 바꾼 SQL (안의 따옴표는 `_`). q 따옴표를 모르는 토큰 분석에 넘긴다.
 * 위치는 그대로지만 글자가 다르므로 화면에 보여 주거나 실행하지 않는다
 */
export const plainQQuotes = (sql: string): string => {
  if (!/q'/i.test(sql)) return sql;
  let out = '';
  let copied = 0;
  let i = 0;
  while (i < sql.length) {
    const c = sql[i];
    if (c === '-' && sql[i + 1] === '-') {
      const e = sql.indexOf('\n', i);
      i = e < 0 ? sql.length : e;
    } else if (c === '/' && sql[i + 1] === '*') {
      const e = sql.indexOf('*/', i + 2);
      i = e < 0 ? sql.length : e + 2;
    } else if (c === "'" || c === '"') {
      const e = sql.indexOf(c, i + 1);
      i = e < 0 ? sql.length : e + 1;
    } else {
      const end = 'nNqQ'.includes(c) ? qQuoteEnd(sql, i) : -1;
      if (end < 0) {
        i++;
        continue;
      }
      out += `${sql.slice(copied, i)}'${sql.slice(i + 1, end - 1).replace(/'/g, '_')}'`;
      copied = i = end;
    }
  }
  return out + sql.slice(copied);
};
