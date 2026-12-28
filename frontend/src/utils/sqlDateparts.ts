import type { SqlToken } from './sqlAliases';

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
export const isMssqlDatepart = (tokens: SqlToken[], i: number): boolean => {
  const [part, open, fn] = [tokens[i], tokens[i - 1], tokens[i - 2]];
  if (part?.type !== 'word' || open?.text !== '(' || fn?.type !== 'word' || tokens[i - 3]?.text === '.') return false;
  if (tokens[i + 1]?.text !== ',' && tokens[i + 1]?.text !== ')') return false;
  return !!MSSQL_DATEPARTS.get(fn.text.toUpperCase())?.has(part.text.toUpperCase());
};
