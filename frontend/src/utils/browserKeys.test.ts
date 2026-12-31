import { afterEach, describe, expect, it, vi } from 'vitest';
import { blockBrowserKeys, canCancelFrom, shouldBlockBrowserKey } from './browserKeys';

/** DOM 없이 쓰는 가짜 요소: tagName 과 Monaco 안인지만 */
const el = (tagName: string, opts: { monaco?: boolean; type?: string } = {}) =>
  ({ tagName, type: opts.type ?? 'text', isContentEditable: false, closest: (sel: string) => (opts.monaco && sel === '.monaco-editor' ? {} : null) }) as unknown as Element;
const key = (k: string, mods: { ctrl?: boolean; meta?: boolean; shift?: boolean; alt?: boolean } = {}) => ({
  key: k,
  ctrlKey: !!mods.ctrl,
  metaKey: !!mods.meta,
  shiftKey: !!mods.shift,
  altKey: !!mods.alt,
});

describe('canCancelFrom', () => {
  const page = { querySelector: () => null };
  const withDialog = { querySelector: () => ({}) as never };
  it('takes the cancel key from buttons and the page itself', () => {
    for (const target of [el('BODY'), el('BUTTON'), el('DIV'), el('INPUT', { type: 'checkbox' }), null]) expect(canCancelFrom(target, page)).toBe(true);
  });
  it('leaves it to text fields, the editor and dialogs', () => {
    for (const target of [el('INPUT'), el('TEXTAREA'), el('DIV', { monaco: true })]) expect(canCancelFrom(target, page)).toBe(false);
    const inDialog = { ...el('BUTTON'), closest: (sel: string) => (sel.includes('dialog') ? {} : null) } as unknown as Element;
    expect(canCancelFrom(inDialog, page)).toBe(false);
    expect(canCancelFrom(el('BODY'), withDialog)).toBe(false);
  });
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

describe('macOS menu shortcuts', () => {
  const targets = [el('BODY'), el('DIV'), el('INPUT'), el('TEXTAREA'), el('DIV', { monaco: true })];

  it('leaves quit, hide, minimize and full screen to the menu on macOS', () => {
    for (const target of targets) {
      for (const k of ['q', 'Q', 'h', 'm']) expect(shouldBlockBrowserKey(key(k, { meta: true }), target, true), k).toBe(false);
      expect(shouldBlockBrowserKey(key('f', { meta: true, ctrl: true }), target, true)).toBe(false);
    }
  });
  it('still blocks the browser shortcuts the app uses on macOS', () => {
    for (const k of ['p', 's', 'o', 'u', 'g', 'd', 'f', 'e', 'k', 'n']) expect(shouldBlockBrowserKey(key(k, { meta: true }), el('DIV'), true), k).toBe(true);
    // Control 로 누른 키는 메뉴 단축키가 아니다
    expect(shouldBlockBrowserKey(key('q', { ctrl: true }), el('DIV'), true)).toBe(true);
    expect(shouldBlockBrowserKey(key('m', { meta: true, shift: true }), el('DIV'), true)).toBe(true);
  });
  it('changes nothing on Windows and Linux', () => {
    for (const mods of [{ ctrl: true }, { meta: true }]) {
      for (const k of ['q', 'h', 'm']) expect(shouldBlockBrowserKey(key(k, mods), el('DIV'), false), k).toBe(true);
    }
    expect(shouldBlockBrowserKey(key('f', { meta: true, ctrl: true }), el('DIV'), false)).toBe(true);
  });

  describe('blockBrowserKeys', () => {
    afterEach(() => vi.unstubAllGlobals());
    /** 창에 걸린 처리기에 키를 보내고, 페이지가 막았는지(메뉴로 가지 않는지) 돌려준다 */
    const press = (platform: string, k: string, mods: { ctrl?: boolean; meta?: boolean }) => {
      const focus = vi.fn();
      const input = { focus, select: vi.fn() };
      const target = { ...el('DIV'), closest: (sel: string) => (sel === '[data-find-scope]' ? { querySelector: () => input } : null) };
      const listeners: Record<string, (e: unknown) => void> = {};
      vi.stubGlobal('navigator', { platform });
      vi.stubGlobal('document', { body: {} });
      vi.stubGlobal('window', { addEventListener: (type: string, fn: (e: unknown) => void) => (listeners[type] = fn), removeEventListener: () => undefined });
      blockBrowserKeys();
      const preventDefault = vi.fn();
      listeners.keydown({ ...key(k, mods), target, defaultPrevented: false, preventDefault });
      return { blocked: preventDefault.mock.calls.length > 0, find: focus.mock.calls.length > 0 };
    };
    it('does not cancel the macOS menu keys', () => {
      for (const k of ['q', 'h', 'm']) expect(press('MacIntel', k, { meta: true }), k).toEqual({ blocked: false, find: false });
      expect(press('MacIntel', 'f', { meta: true, ctrl: true })).toEqual({ blocked: false, find: false });
      expect(press('MacIntel', 'f', { meta: true })).toEqual({ blocked: true, find: true });
    });
    it('cancels the same keys as before on Windows', () => {
      for (const k of ['q', 'h', 'm']) expect(press('Win32', k, { ctrl: true }), k).toEqual({ blocked: true, find: false });
      expect(press('Win32', 'f', { ctrl: true })).toEqual({ blocked: true, find: true });
    });
  });
});
