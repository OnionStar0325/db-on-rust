/**
 * DataGrip 라이브 템플릿 → Monaco 스니펫 변환.
 *  $VAR$       → ${n:VAR}  (같은 이름은 첫 번째만 placeholder, 이후는 $n 미러)
 *  $END$       → $0
 *  $SELECTION$ → ${TM_SELECTED_TEXT}
 *  $$          → 리터럴 $
 */
export const toMonacoSnippet = (text: string): string => {
  const index = new Map<string, number>();
  let next = 1;
  let out = '';
  let i = 0;

  const escapeLiteral = (s: string) => s.replace(/[\\$}]/g, '\\$&');

  while (i < text.length) {
    if (text[i] === '$') {
      if (text[i + 1] === '$') {
        out += '\\$';
        i += 2;
        continue;
      }
      const close = text.indexOf('$', i + 1);
      const name = close > i ? text.slice(i + 1, close) : '';
      if (close > i && /^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) {
        if (name === 'END') out += '$0';
        else if (name === 'SELECTION') out += '${TM_SELECTED_TEXT}';
        else if (index.has(name)) out += `$${index.get(name)}`;
        else {
          index.set(name, next);
          out += `\${${next}:${name}}`;
          next++;
        }
        i = close + 1;
        continue;
      }
    }
    out += escapeLiteral(text[i]);
    i++;
  }
  return out;
};
