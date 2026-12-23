import { describe, expect, it, vi } from 'vitest';
import { firstLine } from './helpers';
import { isLargeText, updateLargeMode } from '../utils/largeModel';
import { lazyTextRef, modelText, modelTextIs } from '../utils/modelText';

describe('firstLine', () => {
  /** 문서 전체를 나누던 이전 구현 */
  const previous = (sql: string) => {
    const lines = sql.split('\n').map((l) => l.trim()).filter(Boolean);
    return (lines.find((l) => !l.startsWith('--')) ?? lines[0] ?? '').slice(0, 80);
  };
  it('gives the same preview as splitting the whole text', () => {
    for (const sql of ['', '\n', '  \n\n', '-- a', '-- a\n-- b\n', '-- a\r\n  SELECT 1\r\nFROM t', 'SELECT 1', `\n\n${'x'.repeat(200)}`, '-- a\n\nSELECT', '\n--x\n  --y'])
      expect(firstLine(sql)).toBe(previous(sql));
  });
});

describe('lazyTextRef', () => {
  it('reads the text once, when it is needed, and a direct write wins', () => {
    const ref = lazyTextRef('a');
    expect(ref.current).toBe('a');
    const read = vi.fn(() => 'b');
    ref.defer(read);
    expect(read).not.toHaveBeenCalled();
    expect([ref.current, ref.current]).toEqual(['b', 'b']);
    expect(read).toHaveBeenCalledTimes(1);
    ref.defer(() => 'stale');
    ref.current = 'c';
    expect(ref.current).toBe('c');
  });
});

describe('modelText', () => {
  it('builds the text once per version', () => {
    let version = 1;
    const model = { getValue: vi.fn(() => `v${version}`), getVersionId: () => version };
    expect([modelText(model), modelText(model)]).toEqual(['v1', 'v1']);
    expect(model.getValue).toHaveBeenCalledTimes(1);
    version = 2;
    expect(modelText(model)).toBe('v2');
    expect(modelTextIs(model, 'v2')).toBe(true);
    expect(modelTextIs(model, 'other')).toBe(false);
  });
});

describe('large documents', () => {
  it('switches at the limit and back only well below it', () => {
    expect(isLargeText(300_000, 10, false)).toBe(false);
    expect(isLargeText(300_001, 10, false)).toBe(true);
    expect(isLargeText(280_000, 10, true)).toBe(true);
    expect(isLargeText(269_000, 10, true)).toBe(false);
    expect(isLargeText(1, 21 * 1024 * 1024, false)).toBe(true);
  });
  it('does nothing when Monaco has no such check', () => {
    expect(updateLargeMode({}, null)).toBe(null);
    expect(updateLargeMode({}, {})).toBe(null);
  });
});
