import { describe, expect, it, vi } from 'vitest';

vi.mock('monaco-editor/languages/definitions/sql/sql.js', () => ({ conf: {}, language: { keywords: ['SELECT', 'FROM'], operators: ['LEFT'], tokenizer: { root: [[/[\w@#$]+/, 'x']] } } }));

import { loadTestBuiltins } from '../testBuiltins';
import { languageWith } from './sqlLanguage';

const sets = loadTestBuiltins();

/** `FROM` 뒤의 이름을 처리하는 규칙에서 처음 맞는 것 */
const afterFrom = (kind: 'oracle' | 'postgres', text: string) => {
  const lang = languageWith(sets[kind]) as any;
  const lists: Record<string, string[]> = { '@builtinFunctions': lang.builtinFunctions, '@bareFunctions': lang.bareFunctions, '@keywords': lang.keywords };
  for (const rule of lang.tokenizer.tableName) {
    if (!Array.isArray(rule)) continue;
    const m = new RegExp(`^(?:${rule[0].source})`, 'i').exec(text);
    if (!m) continue;
    if (!rule[1].cases) return rule[1].token;
    const hit = Object.keys(rule[1].cases).find((c) => c === '@default' || lists[c]?.includes(m[0].toUpperCase()));
    return rule[1].cases[hit!].token;
  }
};

describe('names after FROM', () => {
  it('calls and functions without parentheses are left to the function rules', () => {
    expect(afterFrom('postgres', 'generate_series(1, 3)')).toBe('@rematch');
    expect(afterFrom('oracle', 'SYSDATE)')).toBe('@rematch');
    expect(afterFrom('oracle', 'emp e')).toBe('table');
    expect(afterFrom('oracle', 'my_func(1)')).toBe('table');
    // 괄호 없이 쓴 함수 이름은 테이블
    expect(afterFrom('postgres', 'generate_series')).toBe('table');
  });
});
