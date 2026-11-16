/**
 * 탭 구분 텍스트(Excel·DataGrip 복사 형식)를 행 × 열 문자열 배열로 나눈다.
 * - 열은 탭, 행은 \n 또는 \r\n 으로 나눈다. 끝의 줄바꿈 하나는 빈 행으로 보지 않는다.
 * - 따옴표로 감싼 값은 안의 탭·줄바꿈을 값으로 보고 "" 를 " 로 바꾼다.
 *   닫는 따옴표 뒤가 구분자나 끝이 아니면 따옴표로 시작하는 일반 값으로 본다.
 */
export const parseTsv = (text: string): string[][] => {
  const n = text.length;
  const isDelim = (ch: string) => ch === '\t' || ch === '\r' || ch === '\n';

  // i 의 따옴표로 시작하는 값을 읽는다. 형식이 맞지 않으면 null
  const readQuoted = (i: number): { value: string; end: number } | null => {
    let value = '';
    let j = i + 1;
    while (j < n) {
      if (text[j] === '"') {
        if (text[j + 1] === '"') {
          value += '"';
          j += 2;
          continue;
        }
        j++;
        return j < n && !isDelim(text[j]) ? null : { value, end: j };
      }
      value += text[j++];
    }
    return null; // 닫는 따옴표가 없음
  };

  const rows: string[][] = [];
  let row: string[] = [];
  let i = 0;
  for (;;) {
    let field: string;
    let j: number;
    const quoted = text[i] === '"' ? readQuoted(i) : null;
    if (quoted) {
      field = quoted.value;
      j = quoted.end;
    } else {
      j = i;
      while (j < n && !isDelim(text[j])) j++;
      field = text.slice(i, j);
    }
    row.push(field);
    if (j >= n) {
      rows.push(row);
      break;
    }
    if (text[j] === '\t') {
      i = j + 1;
      continue;
    }
    rows.push(row);
    row = [];
    i = text[j] === '\r' && text[j + 1] === '\n' ? j + 2 : j + 1;
    if (i >= n) break; // 끝의 줄바꿈
  }
  return rows;
};
