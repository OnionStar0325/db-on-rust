/**
 * 선택 영역 포맷팅 결과를 원문 자리에 맞춘다.
 *
 * - 선택 영역 앞뒤의 공백(줄바꿈 포함)은 그대로 둔다.
 * - 포맷 결과의 둘째 줄부터는 선택이 시작된 줄의 들여쓰기만큼 들여 쓴다.
 *   (들여쓴 서브쿼리나 스크립트 중간의 문장을 선택해 포맷해도 주변 들여쓰기가 유지되도록)
 * - Oracle 의 문장 끝 `/` 줄은 첫 칸에 있어야 하므로 들여 쓰지 않는다.
 * - 여러 줄에 걸친 문자열·인용 식별자 안의 줄은 값이 바뀌지 않도록 들여 쓰지 않는다.
 *
 * @param full      에디터 전체 내용
 * @param start     선택 시작 오프셋
 * @param selected  선택된 원문
 * @param formatted 서버가 포맷한 선택 영역
 */
export const fitSelection = (full: string, start: number, selected: string, formatted: string): string => {
  const lead = selected.match(/^\s*/)?.[0] ?? '';
  const trail = selected.match(/\s*$/)?.[0] ?? '';
  const coreStart = start + lead.length;
  const lineStart = full.lastIndexOf('\n', coreStart - 1) + 1;
  const indent = full.slice(lineStart, coreStart).match(/^[ \t]*/)?.[0] ?? '';
  const body = formatted.trim();
  if (!indent) return lead + body + trail;

  const quoted = linesStartingInQuote(body);
  const out = body
    .split('\n')
    .map((line, i) => (i === 0 || line === '' || line === '/' || quoted.has(i) ? line : indent + line))
    .join('\n');
  return lead + out + trail;
};

/** 문자열('…')·인용 식별자("…", `…`) 안에서 시작하는 줄 번호들. 주석 안의 따옴표는 무시한다. */
const linesStartingInQuote = (text: string): Set<number> => {
  const lines = new Set<number>();
  let quote: string | null = null;
  let comment: 'line' | 'block' | null = null;
  let line = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '\n') {
      line++;
      if (comment === 'line') comment = null;
      if (quote) lines.add(line);
      continue;
    }
    if (comment === 'block') {
      if (c === '*' && text[i + 1] === '/') {
        comment = null;
        i++;
      }
    } else if (comment === 'line') {
      // 줄 끝까지 무시
    } else if (quote) {
      if (c === quote) {
        if (text[i + 1] === quote) i++; // '' 이스케이프
        else quote = null;
      }
    } else if (c === '-' && text[i + 1] === '-') {
      comment = 'line';
    } else if (c === '/' && text[i + 1] === '*') {
      comment = 'block';
      i++;
    } else if (c === "'" || c === '"' || c === '`') {
      quote = c;
    }
  }
  return lines;
};
