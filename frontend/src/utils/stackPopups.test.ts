import { describe, expect, it } from 'vitest';
import { maxHintHeight, placeList, PopupSpace, stackPopups } from './stackPopups';

const space = (o: Partial<PopupSpace>): PopupSpace => ({
  cursorTop: 77, cursorBottom: 95, windowHeight: 860, hintHeight: 88, listHeight: 216, minListHeight: 40, ...o,
});
/** 목록이 차지하는 범위와 도움말이 차지하는 범위가 겹치지 않고 둘 다 창 안에 있는지 */
const clear = (s: PopupSpace) => {
  const p = placeList(s);
  const hintAbove = s.cursorTop - s.hintHeight >= 22;
  const hint = hintAbove ? [s.cursorTop - s.hintHeight, s.cursorTop] : [s.cursorBottom, s.cursorBottom + s.hintHeight];
  const list = p.side === 'above' ? [s.cursorTop - p.offset - p.height, s.cursorTop - p.offset] : [s.cursorBottom + p.offset, s.cursorBottom + p.offset + p.height];
  return (list[1] <= hint[0] || list[0] >= hint[1]) && list[0] >= 0 && list[1] <= s.windowHeight;
};

describe('placeList', () => {
  it('puts the list under the hint when both go below the first lines', () => {
    expect(placeList(space({}))).toEqual({ side: 'below', offset: 88, height: 216 });
  });
  it('leaves the list next to the cursor when the hint is above', () => {
    expect(placeList(space({ cursorTop: 200, cursorBottom: 218 }))).toEqual({ side: 'below', offset: 0, height: 216 });
  });
  it('puts the list over the hint near the bottom of the window', () => {
    expect(placeList(space({ cursorTop: 780, cursorBottom: 798 }))).toEqual({ side: 'above', offset: 88, height: 216 });
  });
  it('shortens the list in a small window instead of covering the hint', () => {
    expect(placeList(space({ windowHeight: 360 }))).toEqual({ side: 'below', offset: 88, height: 153 });
  });
  it('keeps the side Monaco has locked', () => {
    expect(placeList(space({ cursorTop: 780, cursorBottom: 798 }), 'below')).toMatchObject({ side: 'below', offset: 0, height: 40 });
  });
  it('never overlaps from the smallest window up, wherever the cursor is', () => {
    for (const windowHeight of [420, 628, 860, 1380]) {
      for (let cursorTop = 77; cursorTop < windowHeight - 60; cursorTop += 9) {
        for (const wanted of [40, 88, 160, 250]) {
          const line = { cursorTop, cursorBottom: cursorTop + 18, windowHeight };
          expect(clear(space({ ...line, hintHeight: Math.min(wanted, maxHintHeight(line)) })), JSON.stringify({ ...line, wanted })).toBe(true);
        }
      }
    }
  });
});

describe('stackPopups', () => {
  it('does nothing when Monaco has a different structure', () => {
    expect(stackPopups({})).toBe(false);
    expect(stackPopups({ getContribution: () => ({ widget: { value: {} } }) })).toBe(false);
  });
});
