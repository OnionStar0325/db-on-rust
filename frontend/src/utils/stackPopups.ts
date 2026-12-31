/** Monaco 의 콘텐츠 위젯이 창 위아래로 남기는 여백 */
const EDGE = 22;
/** 추천 목록의 테두리 (위아래 1px) */
const BORDER = 2;

export interface PopupSpace {
  /** 커서 줄의 위와 아래 (창 기준) */
  cursorTop: number;
  cursorBottom: number;
  windowHeight: number;
  /** 인자 도움말의 높이 */
  hintHeight: number;
  /** 추천 목록의 높이와, 한 항목이라도 보이는 최소 높이 */
  listHeight: number;
  minListHeight: number;
}

export type Side = 'above' | 'below';

/** Monaco 가 인자 도움말을 두는 쪽: 위에 들어가면 위, 아니면 아래, 둘 다 안 되면 위 */
const hintSideOf = (s: PopupSpace): Side =>
  s.cursorTop - s.hintHeight >= EDGE || s.cursorBottom + s.hintHeight > s.windowHeight - EDGE ? 'above' : 'below';

/** 커서 줄 한쪽에서 추천 목록이 쓸 수 있는 높이. 인자 도움말이 있는 쪽은 그만큼 준다 */
const roomOn = (side: Side, s: PopupSpace, hint: Side): number =>
  (side === 'above' ? s.cursorTop : s.windowHeight - s.cursorBottom) - EDGE - BORDER - (side === hint ? s.hintHeight : 0);

/** 인자 도움말의 최대 높이: 커서 위아래 중 넓은 쪽의 절반. 긴 설명이 목록의 자리를 모두 차지하지 않게 한다 */
export const maxHintHeight = (s: Pick<PopupSpace, 'cursorTop' | 'cursorBottom' | 'windowHeight'>): number =>
  Math.max(60, Math.floor((Math.max(s.cursorTop, s.windowHeight - s.cursorBottom) - EDGE) / 2));

/**
 * 추천 목록을 인자 도움말과 겹치지 않게 둘 자리. 도움말은 Monaco 가 둔 대로 커서 옆에 두고, 목록이 같은 쪽이면 도움말 너머에 둔다.
 * offset: 커서 줄에서 더 떨어뜨리는 거리. locked: 목록이 이미 떠 있어 바꿀 수 없는 쪽
 */
export const placeList = (s: PopupSpace, locked?: Side): { side: Side; offset: number; height: number } => {
  const hint = hintSideOf(s);
  const [above, below] = [roomOn('above', s, hint), roomOn('below', s, hint)];
  const side = locked ?? (s.listHeight <= below || below >= above ? 'below' : 'above');
  const room = side === 'above' ? above : below;
  return { side, offset: side === hint ? s.hintHeight : 0, height: Math.max(s.minListHeight, Math.min(s.listHeight, room)) };
};

const [ABOVE, BELOW] = [1, 2];

/**
 * 추천 목록과 인자 도움말이 함께 떠 있을 때 겹치지 않게 한다. Monaco 는 둘의 자리를 따로 정해, 첫 몇 줄에서는 둘 다 커서 아래에 겹친다.
 * 내부 API 라 구조가 바뀌면 아무것도 하지 않는다 (Monaco 기본 동작).
 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function stackPopups(editor: any): boolean {
  try {
    const list = editor.getContribution?.('editor.contrib.suggestController')?.widget?.value;
    const hint = editor.getContribution?.('editor.controller.parameterHints')?.widget?.value;
    const layout = list?._layout;
    const place = list?._contentWidget;
    if (typeof layout !== 'function' || typeof place?.setPreference !== 'function' || typeof hint?.getDomNode !== 'function') return false;

    let limited = false;
    const adjust = () => {
      const root: HTMLElement = list.element.domNode;
      const at = hint.visible ? editor.getScrolledVisiblePosition(editor.getPosition()) : null;
      if (!at) {
        root.style.marginTop = '';
        return;
      }
      const cursorTop = editor.getDomNode().getBoundingClientRect().top + at.top;
      const line = { cursorTop, cursorBottom: cursorTop + at.height, windowHeight: root.ownerDocument.body.clientHeight };
      const node: HTMLElement = hint.getDomNode();
      const cap = maxHintHeight(line);
      if (node.offsetHeight > cap) {
        limited = true;
        for (const el of [node, node.querySelector<HTMLElement>('.phwrapper')]) if (el) el.style.maxHeight = `${cap}px`;
        editor.layoutContentWidget(hint);
      }
      const { width, height } = list.element.size;
      const info = list.getLayoutInfo();
      const space = { ...line, hintHeight: node.offsetHeight, listHeight: height, minListHeight: Math.min(height, info.itemHeight + info.statusBarHeight) };
      let spot = placeList(space);
      place.setPreference(spot.side === 'above' ? ABOVE : BELOW);
      // 목록이 떠 있는 동안 Monaco 가 자리를 고정했으면 그쪽에 맞춘다
      const actual: Side = place._preference === ABOVE ? 'above' : 'below';
      if (actual !== spot.side) spot = placeList(space, actual);
      root.style.marginTop = spot.offset === 0 ? '' : `${spot.side === 'above' ? -spot.offset : spot.offset}px`;
      if (spot.height < height) {
        // 줄이기 전 높이를 남겨, 도움말이 사라지면 원래 높이로 돌아간다
        const wanted = list._cappedHeight?.wanted ?? height;
        const max = list.element.maxSize;
        list.element.maxSize = max.with(undefined, spot.height);
        list._resize(width, spot.height);
        list._cappedHeight = { wanted, capped: spot.height };
      } else place.layout();
    };
    list._layout = function (this: unknown, ...args: unknown[]) {
      layout.apply(this, args);
      try {
        adjust();
      } catch {
        // 자리를 맞추지 못해도 Monaco 가 둔 자리에 그대로 보인다
      }
    };

    // 도움말이 뜨거나 사라지거나 내용이 바뀌면 떠 있는 목록의 자리를 다시 맞춘다
    let queued = false;
    const relayout = () => {
      if (queued) return;
      queued = true;
      queueMicrotask(() => {
        queued = false;
        if (limited && !hint.visible) {
          limited = false;
          hint.updateMaxHeight?.();
        }
        // 'visible' 클래스는 목록이 뜬 뒤 늦게 붙으므로, 자리가 있는지로 떠 있는지 본다
        if (editor.getModel?.() && place.getPosition?.()) list._layout(list.element.size);
      });
    };
    for (const name of ['show', 'hide', 'render'] as const) {
      const original = hint[name];
      if (typeof original !== 'function') continue;
      hint[name] = function (this: unknown, ...args: unknown[]) {
        const result = original.apply(this, args);
        relayout();
        return result;
      };
    }
    return true;
  } catch {
    return false;
  }
}
