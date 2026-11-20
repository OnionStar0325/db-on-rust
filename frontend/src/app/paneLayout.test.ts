import { describe, expect, it } from 'vitest';
import { PaneLayout, closePane, focusedPane, paneOfTab, panesOf, parseLayout, reconcileLayout, samePane, singlePaneLayout, splitWithTab } from './paneLayout';

const ids = (l: PaneLayout) => panesOf(l.root).map((p) => p.tabIds);

describe('reconcileLayout', () => {
  it('returns the same layout when nothing changed', () => {
    const l = singlePaneLayout(['a', 'b'], 'a');
    expect(reconcileLayout(l, ['a', 'b'], 'a')).toBe(l);
  });

  it('puts new tabs into the focused pane and removes closed ones', () => {
    const base = singlePaneLayout(['a', 'b'], 'b');
    const l = splitWithTab(base, 'b', 'right', base.focusedPaneId).layout;
    // b 는 새 창(포커스). 새 탭 c 는 포커스 창으로
    const r = reconcileLayout(l, ['a', 'b', 'c'], 'c');
    expect(ids(r)).toEqual([['a'], ['b', 'c']]);
    expect(focusedPane(r).activeTabId).toBe('c');
    // b, c 를 닫으면 오른쪽 창이 닫히고 a 창 하나만 남는다
    const closed = reconcileLayout(r, ['a'], 'a');
    expect(closed.root.kind).toBe('pane');
    expect(ids(closed)).toEqual([['a']]);
  });

  it('moves focus to the pane holding the active tab', () => {
    const base = singlePaneLayout(['a', 'b'], 'a');
    const { layout } = splitWithTab(base, 'b', 'down', base.focusedPaneId);
    const r = reconcileLayout(layout, ['a', 'b'], 'a');
    expect(focusedPane(r).tabIds).toEqual(['a']);
  });

  it('picks the most recently used tab when a pane loses its active tab', () => {
    const l = singlePaneLayout(['a', 'b', 'c'], 'c');
    const used: Record<string, number> = { a: 5, b: 9 };
    const r = reconcileLayout(l, ['a', 'b'], 'b', (id) => used[id] ?? 0);
    expect(focusedPane(r).activeTabId).toBe('b');
  });
});

describe('splitWithTab', () => {
  it('moves the tab into a new pane to the right and leaves the stay tab behind', () => {
    const base = singlePaneLayout(['a'], 'a');
    const { layout, newPaneId } = splitWithTab(base, 'a', 'right', base.focusedPaneId, 'fresh');
    expect(layout.root.kind).toBe('split');
    expect(layout.root.kind === 'split' && layout.root.dir).toBe('row');
    expect(ids(layout)).toEqual([['fresh'], ['a']]);
    expect(layout.focusedPaneId).toBe(newPaneId);
  });

  it('adds a sibling for the same direction and nests for the other', () => {
    const base = singlePaneLayout(['a', 'b', 'c'], 'a');
    const one = splitWithTab(base, 'b', 'right', base.focusedPaneId).layout;
    const two = splitWithTab(one, 'c', 'right', paneOfTab(one, 'b')!.id).layout;
    expect(two.root.kind === 'split' && two.root.children.length).toBe(3);
    expect(two.root.kind === 'split' && two.root.sizes.reduce((x, y) => x + y)).toBeCloseTo(1);
    const three = splitWithTab(two, 'a', 'down', paneOfTab(two, 'c')!.id).layout;
    // a 가 빠진 첫 창은 닫히고, c 창 아래에 a 창이 생긴다
    expect(ids(three)).toEqual([['b'], ['c'], ['a']]);
    const root = three.root;
    expect(root.kind === 'split' && root.children[1].kind).toBe('split');
  });

  it('closes the source pane when its last tab moves to another pane', () => {
    const base = singlePaneLayout(['a', 'b'], 'a');
    const one = splitWithTab(base, 'b', 'right', base.focusedPaneId).layout;
    const moved = splitWithTab(one, 'b', 'down', paneOfTab(one, 'a')!.id).layout;
    expect(ids(moved)).toEqual([['a'], ['b']]);
    expect(moved.root.kind === 'split' && moved.root.dir).toBe('col');
  });
});

describe('samePane', () => {
  it('samePane treats unknown tabs as the focused pane', () => {
    const base = singlePaneLayout(['a', 'b'], 'a');
    const { layout } = splitWithTab(base, 'b', 'right', base.focusedPaneId);
    expect(samePane(layout, 'a', 'b')).toBe(false);
    expect(samePane(layout, 'a', 'new')).toBe(true);
  });
});

describe('parseLayout', () => {
  it('accepts a saved layout and rejects broken ones', () => {
    const base = singlePaneLayout(['a', 'b'], 'a');
    const { layout } = splitWithTab(base, 'b', 'right', base.focusedPaneId);
    expect(parseLayout(JSON.parse(JSON.stringify(layout)))).toEqual(layout);
    expect(parseLayout({ root: { kind: 'split', id: 'x', dir: 'row', children: [], sizes: [] }, focusedPaneId: 'x' })).toBeNull();
    // 같은 탭이 두 창에 있으면 버린다
    const dup = { root: { kind: 'split', id: 's', dir: 'row', sizes: [0.5, 0.5], children: [
      { kind: 'pane', id: 'p1', tabIds: ['a'], activeTabId: 'a' },
      { kind: 'pane', id: 'p2', tabIds: ['a'], activeTabId: 'a' },
    ] }, focusedPaneId: 'p1' };
    expect(parseLayout(dup)).toBeNull();
  });
});

describe('closePane', () => {
  it('moves the tabs to the previous pane and keeps the active tab when the closed pane was focused', () => {
    const base = singlePaneLayout(['a', 'b', 'c'], 'a');
    const two = splitWithTab(base, 'b', 'right', base.focusedPaneId).layout; // [a, c] | [b] (b 포커스)
    const closed = closePane(two, paneOfTab(two, 'b')!.id);
    expect(closed.root.kind).toBe('pane');
    expect(ids(closed)).toEqual([['a', 'c', 'b']]);
    expect(focusedPane(closed).activeTabId).toBe('b');
  });

  it('uses the next pane for the first pane and keeps focus elsewhere', () => {
    const base = singlePaneLayout(['a', 'b', 'c'], 'a');
    const two = splitWithTab(base, 'b', 'right', base.focusedPaneId).layout;
    const three = splitWithTab(two, 'c', 'down', paneOfTab(two, 'b')!.id).layout; // [a] | ([b] / [c]) (c 포커스)
    const closed = closePane(three, paneOfTab(three, 'a')!.id);
    expect(ids(closed)).toEqual([['b', 'a'], ['c']]);
    expect(focusedPane(closed).tabIds).toEqual(['c']);
    expect(paneOfTab(closed, 'a')!.activeTabId).toBe('b');
  });

  it('does nothing for a single pane', () => {
    const base = singlePaneLayout(['a'], 'a');
    expect(closePane(base, base.focusedPaneId)).toBe(base);
  });
});
