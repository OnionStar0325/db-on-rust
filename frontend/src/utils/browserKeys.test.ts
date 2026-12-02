import { describe, expect, it } from 'vitest';
import { shouldBlockBrowserKey } from './browserKeys';

/** DOM 없이 쓰는 가짜 요소: tagName 과 Monaco 안인지만 */
const el = (tagName: string, opts: { monaco?: boolean; type?: string } = {}) =>
  ({ tagName, type: opts.type ?? 'text', isContentEditable: false, closest: (sel: string) => (opts.monaco && sel === '.monaco-editor' ? {} : null) }) as unknown as Element;
const key = (k: string, mods: { ctrl?: boolean; shift?: boolean; alt?: boolean } = {}) => ({
  key: k,
  ctrlKey: !!mods.ctrl,
  metaKey: false,
  shiftKey: !!mods.shift,
  altKey: !!mods.alt,
});

describe('shouldBlockBrowserKey', () => {
  const div = el('DIV');
  it('blocks browser shortcuts outside text fields', () => {
    for (const k of ['a', 'p', 's', 'o', 'u', 'g', 'h', 'j', 'd', 'f']) expect(shouldBlockBrowserKey(key(k, { ctrl: true }), div), k).toBe(true);
    expect(shouldBlockBrowserKey(key('Delete', { ctrl: true, shift: true }), div)).toBe(true);
    expect(shouldBlockBrowserKey(key('F3'), div)).toBe(true);
    expect(shouldBlockBrowserKey(key('F7'), div)).toBe(true);
  });
  it('keeps text editing keys in inputs and the editor', () => {
    for (const target of [el('INPUT'), el('TEXTAREA'), el('DIV', { monaco: true })]) {
      for (const k of ['a', 'c', 'v', 'x', 'z']) expect(shouldBlockBrowserKey(key(k, { ctrl: true }), target), k).toBe(false);
      // 인쇄·저장은 어디서든 막는다
      expect(shouldBlockBrowserKey(key('p', { ctrl: true }), target)).toBe(true);
    }
    // 체크박스는 텍스트 입력이 아니다
    expect(shouldBlockBrowserKey(key('a', { ctrl: true }), el('INPUT', { type: 'checkbox' }))).toBe(true);
  });
  it('leaves copy, reload, devtools, zoom and plain typing alone', () => {
    expect(shouldBlockBrowserKey(key('c', { ctrl: true }), div)).toBe(false);
    expect(shouldBlockBrowserKey(key('r', { ctrl: true }), div)).toBe(false);
    expect(shouldBlockBrowserKey(key('F5'), div)).toBe(false);
    expect(shouldBlockBrowserKey(key('F12'), div)).toBe(false);
    expect(shouldBlockBrowserKey(key('+', { ctrl: true }), div)).toBe(false);
    expect(shouldBlockBrowserKey(key('0', { ctrl: true }), div)).toBe(false);
    expect(shouldBlockBrowserKey(key('a'), div)).toBe(false);
  });
});
