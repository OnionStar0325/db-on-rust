/**
 * 에디터 영역 분할 배치.
 *
 * - 배치는 트리다: 잎(pane)은 에디터 창 하나(자기 탭 목록과 활성 탭), 가지(split)는 창들을 가로(row) 또는 세로(col)로 나눈다.
 * - 탭 하나는 정확히 한 창에 속한다. 포커스가 있는 창의 활성 탭이 앱 전체의 활성 탭(activeTabId)이다.
 * - 탭 목록(App 의 tabs)이 바뀌면 `reconcileLayout` 이 배치를 맞춘다: 없어진 탭을 빼고, 어느 창에도 없는 새 탭은
 *   포커스 창에 넣고, 빈 창은 닫고, 활성 탭이 있는 창으로 포커스를 옮긴다. 그래서 탭 동작(추가·닫기·전환)은 배치를 몰라도 된다.
 * - 결과 그리드(하단 패널)는 나누지 않는다. 포커스 창의 활성 탭 결과를 보여 준다.
 */

export interface PaneLeaf {
  kind: 'pane';
  id: string;
  /** 이 창의 탭 (탭 바 순서) */
  tabIds: string[];
  /** 이 창에 보이는 탭 */
  activeTabId: string;
}

export interface PaneSplit {
  kind: 'split';
  id: string;
  /** row: 좌우로 나눔, col: 위아래로 나눔 */
  dir: 'row' | 'col';
  children: PaneNode[];
  /** 자식별 비율 (합 1) */
  sizes: number[];
}

export type PaneNode = PaneLeaf | PaneSplit;

export interface PaneLayout {
  root: PaneNode;
  /** 포커스가 있는 창 */
  focusedPaneId: string;
}

/** 오른쪽(right) 또는 아래(down)로 분할 */
export type SplitSide = 'right' | 'down';

let seq = 0;
export const newPaneId = () => `pane-${Date.now().toString(36)}-${(seq++).toString(36)}`;

export const singlePaneLayout = (tabIds: string[], activeTabId: string): PaneLayout => {
  const id = newPaneId();
  return { root: { kind: 'pane', id, tabIds: [...tabIds], activeTabId }, focusedPaneId: id };
};

/** 화면 순서(왼쪽 위부터)의 창 목록 */
export const panesOf = (node: PaneNode): PaneLeaf[] => (node.kind === 'pane' ? [node] : node.children.flatMap(panesOf));

export const paneOfTab = (layout: PaneLayout, tabId: string): PaneLeaf | undefined =>
  panesOf(layout.root).find((p) => p.tabIds.includes(tabId));

export const focusedPane = (layout: PaneLayout): PaneLeaf =>
  panesOf(layout.root).find((p) => p.id === layout.focusedPaneId) ?? panesOf(layout.root)[0];

/** 두 탭이 같은 창에 있는지 (어느 한쪽이 배치에 없으면 같은 창으로 본다: 새 탭은 포커스 창에 들어간다) */
export const samePane = (layout: PaneLayout, a: string, b: string): boolean => {
  const pa = paneOfTab(layout, a);
  const pb = paneOfTab(layout, b);
  return !pa || !pb || pa.id === pb.id;
};

const mapNode = (node: PaneNode, fn: (leaf: PaneLeaf) => PaneNode | null): PaneNode | null => {
  if (node.kind === 'pane') return fn(node);
  const kept: { child: PaneNode; size: number }[] = [];
  node.children.forEach((c, i) => {
    const next = mapNode(c, fn);
    if (next) kept.push({ child: next, size: node.sizes[i] ?? 1 / node.children.length });
  });
  if (kept.length === 0) return null;
  if (kept.length === 1) return kept[0].child;
  const total = kept.reduce((n, k) => n + k.size, 0) || 1;
  const changed = kept.length !== node.children.length || kept.some((k, i) => k.child !== node.children[i]);
  if (!changed) return node;
  return { ...node, children: kept.map((k) => k.child), sizes: kept.map((k) => k.size / total) };
};

/** 같은 방향의 가지가 겹쳐 있으면 하나로 편다 (분할 뒤 정리) */
const flatten = (node: PaneNode): PaneNode => {
  if (node.kind === 'pane') return node;
  const children: PaneNode[] = [];
  const sizes: number[] = [];
  node.children.forEach((c, i) => {
    const f = flatten(c);
    if (f.kind === 'split' && f.dir === node.dir) {
      f.children.forEach((cc, j) => {
        children.push(cc);
        sizes.push(node.sizes[i] * f.sizes[j]);
      });
    } else {
      children.push(f);
      sizes.push(node.sizes[i]);
    }
  });
  const same = children.length === node.children.length && children.every((c, i) => c === node.children[i]);
  return same ? node : { ...node, children, sizes };
};

/**
 * 탭 목록에 배치를 맞춘다. 바뀐 것이 없으면 같은 객체를 돌려준다.
 * @param tabIds 지금 있는 탭 (탭 목록 순서)
 * @param activeTabId 앱의 활성 탭 (그 탭이 있는 창이 포커스 창이 된다)
 * @param lastUsed 탭별 최근 사용 시각 (창의 활성 탭이 없어졌을 때 다음 탭 선택)
 */
export const reconcileLayout = (
  layout: PaneLayout,
  tabIds: string[],
  activeTabId: string,
  lastUsed: (id: string) => number = () => 0,
): PaneLayout => {
  const exists = new Set(tabIds);
  const placed = new Set(panesOf(layout.root).flatMap((p) => p.tabIds));
  const orphans = tabIds.filter((id) => !placed.has(id));
  // 새 탭을 넣을 창: 포커스 창 (없으면 첫 창)
  const target = focusedPane(layout).id;

  // 1) 없어진 탭을 빼고 새 탭을 포커스 창에 넣는다 (빈 창 정리보다 먼저: 마지막 탭을 닫고 새 콘솔이 생긴 창은 남는다)
  let root = mapNode(layout.root, (p) => {
    const kept = p.tabIds.filter((id) => exists.has(id));
    const ids = p.id === target ? [...kept, ...orphans] : kept;
    if (ids.length === 0) return null;
    let active = ids.includes(p.activeTabId) ? p.activeTabId : ids.reduce((a, b) => (lastUsed(b) > lastUsed(a) ? b : a));
    if (ids.includes(activeTabId)) active = activeTabId;
    const same = ids.length === p.tabIds.length && ids.every((id, i) => id === p.tabIds[i]) && active === p.activeTabId;
    return same ? p : { ...p, tabIds: ids, activeTabId: active };
  });
  if (!root) return tabIds.length > 0 ? singlePaneLayout(tabIds, exists.has(activeTabId) ? activeTabId : tabIds[0]) : layout;
  root = flatten(root);

  // 2) 활성 탭이 있는 창이 포커스 창
  const panes = panesOf(root);
  const focused = panes.find((p) => p.tabIds.includes(activeTabId)) ?? panes.find((p) => p.id === layout.focusedPaneId) ?? panes[0];
  if (root === layout.root && focused.id === layout.focusedPaneId) return layout;
  return { root, focusedPaneId: focused.id };
};

/**
 * 탭을 새 창으로 옮겨 기준 창(anchorPaneId)의 오른쪽/아래에 연다. 새 창이 포커스 창이 된다.
 * 기준 창에 그 탭 하나만 있으면 `stayTabId`(새 빈 콘솔)를 기준 창에 남긴다 (호출하는 쪽이 탭 목록에 넣는다).
 * 다른 창에서 옮겨 와 원래 창이 비면 그 창은 닫힌다.
 */
export const splitWithTab = (
  layout: PaneLayout,
  tabId: string,
  side: SplitSide,
  anchorPaneId: string,
  stayTabId?: string,
): { layout: PaneLayout; newPaneId: string } => {
  const fresh: PaneLeaf = { kind: 'pane', id: newPaneId(), tabIds: [tabId], activeTabId: tabId };
  const dir = side === 'right' ? 'row' : 'col';
  // 탭을 원래 창에서 뺀다 (기준 창이 비면 남길 탭을 넣는다)
  let root = mapNode(layout.root, (p) => {
    if (!p.tabIds.includes(tabId) && !(p.id === anchorPaneId && stayTabId)) return p;
    let ids = p.tabIds.filter((id) => id !== tabId);
    if (p.id === anchorPaneId && ids.length === 0 && stayTabId) ids = [stayTabId];
    if (ids.length === 0 && p.id !== anchorPaneId) return null;
    if (ids.length === 0) return p; // 기준 창은 비워 두지 않는다 (남길 탭이 없으면 그대로)
    const active = ids.includes(p.activeTabId) ? p.activeTabId : ids[ids.length - 1];
    return { ...p, tabIds: ids, activeTabId: active };
  })!;
  // 기준 창 옆에 새 창을 넣는다
  const insert = (node: PaneNode): PaneNode => {
    if (node.kind === 'pane') {
      if (node.id !== anchorPaneId) return node;
      return { kind: 'split', id: newPaneId(), dir, children: [node, fresh], sizes: [0.5, 0.5] };
    }
    const i = node.children.findIndex((c) => c.kind === 'pane' && c.id === anchorPaneId);
    if (i >= 0 && node.dir === dir) {
      // 같은 방향이면 형제로 넣고 기준 창의 몫을 반으로 나눈다
      const children = [...node.children.slice(0, i + 1), fresh, ...node.children.slice(i + 1)];
      const half = node.sizes[i] / 2;
      const sizes = [...node.sizes.slice(0, i), half, half, ...node.sizes.slice(i + 1)];
      return { ...node, children, sizes };
    }
    return { ...node, children: node.children.map(insert) };
  };
  root = flatten(insert(root));
  return { layout: { root, focusedPaneId: fresh.id }, newPaneId: fresh.id };
};

/**
 * 창을 닫고 그 창의 탭을 이웃 창(같은 가지의 바로 앞 창, 맨 앞이면 바로 뒤 창)으로 옮긴다. 탭은 닫지 않는다.
 * 닫는 창에 포커스가 있었으면 이웃 창이 포커스를 받고 같은 탭을 계속 보여 준다 (활성 탭이 바뀌지 않는다).
 * 창이 하나뿐이거나 없는 창이면 그대로 돌려준다.
 */
export const closePane = (layout: PaneLayout, paneId: string): PaneLayout => {
  const closing = panesOf(layout.root).find((p) => p.id === paneId);
  if (!closing || layout.root.kind === 'pane') return layout;
  // 이웃: 같은 부모 가지에서 앞 형제(의 마지막 창), 없으면 뒤 형제(의 첫 창)
  const findNeighbor = (node: PaneNode): PaneLeaf | null => {
    if (node.kind === 'pane') return null;
    const i = node.children.findIndex((c) => c.kind === 'pane' && c.id === paneId);
    if (i >= 0) {
      const prev = node.children[i - 1];
      if (prev) return panesOf(prev)[panesOf(prev).length - 1];
      return panesOf(node.children[i + 1])[0];
    }
    for (const c of node.children) {
      const n = findNeighbor(c);
      if (n) return n;
    }
    return null;
  };
  const neighbor = findNeighbor(layout.root);
  if (!neighbor) return layout;
  const wasFocused = layout.focusedPaneId === paneId;
  const removed = mapNode(layout.root, (p) => {
    if (p.id === paneId) return null;
    if (p.id !== neighbor.id) return p;
    return { ...p, tabIds: [...p.tabIds, ...closing.tabIds], activeTabId: wasFocused ? closing.activeTabId : p.activeTabId };
  });
  if (!removed) return layout;
  return { root: flatten(removed), focusedPaneId: wasFocused ? neighbor.id : layout.focusedPaneId };
};

/** 가지의 자식 비율을 바꾼다 */
export const resizeSplit = (layout: PaneLayout, splitId: string, sizes: number[]): PaneLayout => {
  const walk = (node: PaneNode): PaneNode =>
    node.kind === 'pane' ? node : node.id === splitId ? { ...node, sizes } : { ...node, children: node.children.map(walk) };
  return { ...layout, root: walk(layout.root) };
};

/** 저장값 검사: 모양이 맞고 탭이 겹치지 않을 때만 쓴다 (탭 목록과의 차이는 reconcileLayout 이 맞춘다) */
export const parseLayout = (raw: unknown): PaneLayout | null => {
  const seen = new Set<string>();
  const valid = (n: unknown): n is PaneNode => {
    if (!n || typeof n !== 'object') return false;
    const o = n as Record<string, unknown>;
    if (typeof o.id !== 'string') return false;
    if (o.kind === 'pane') {
      if (!Array.isArray(o.tabIds) || typeof o.activeTabId !== 'string') return false;
      for (const id of o.tabIds) {
        if (typeof id !== 'string' || seen.has(id)) return false;
        seen.add(id);
      }
      return true;
    }
    if (o.kind === 'split') {
      return (
        (o.dir === 'row' || o.dir === 'col') &&
        Array.isArray(o.children) &&
        o.children.length >= 2 &&
        Array.isArray(o.sizes) &&
        o.sizes.length === o.children.length &&
        o.sizes.every((x) => typeof x === 'number' && x > 0) &&
        o.children.every(valid)
      );
    }
    return false;
  };
  const r = raw as { root?: unknown; focusedPaneId?: unknown } | null;
  if (!r || !valid(r.root) || typeof r.focusedPaneId !== 'string') return null;
  return { root: r.root, focusedPaneId: r.focusedPaneId };
};
