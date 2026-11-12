/** JSON View 한 줄의 토큰 종류 (색상 구분용) */
export type JsonTokenKind = 'key' | 'string' | 'number' | 'literal' | 'punct' | 'text';

export interface JsonToken {
  kind: JsonTokenKind;
  text: string;
}

// 문자열(뒤에 ':' 가 오면 노드명), 숫자, true/false/null, 구두점
const TOKEN = /("(?:\\.|[^"\\])*")(\s*:)?|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|\b(?:true|false|null)\b|[{}[\],:]/g;

/** JSON.stringify(…, null, 2) 로 만든 한 줄을 토큰으로 나눈다. 토큰이 아닌 부분(들여쓰기 등)은 'text' */
export const tokenizeJsonLine = (line: string): JsonToken[] => {
  const out: JsonToken[] = [];
  let last = 0;
  for (const m of line.matchAll(TOKEN)) {
    const idx = m.index ?? 0;
    if (idx > last) out.push({ kind: 'text', text: line.slice(last, idx) });
    if (m[1] !== undefined) {
      out.push({ kind: m[2] !== undefined ? 'key' : 'string', text: m[1] });
      if (m[2] !== undefined) out.push({ kind: 'punct', text: m[2] });
    } else {
      const t = m[0];
      const kind: JsonTokenKind = /^[{}[\],:]$/.test(t) ? 'punct' : /^(true|false|null)$/.test(t) ? 'literal' : 'number';
      out.push({ kind, text: t });
    }
    last = idx + m[0].length;
  }
  if (last < line.length) out.push({ kind: 'text', text: line.slice(last) });
  return out;
};
