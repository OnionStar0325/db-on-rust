import { describe, expect, it } from 'vitest';
import { fitSides, maxBottom, maxRight, maxSidebar, MIN_MAIN, MIN_RIGHT, MIN_SIDEBAR, RightMode } from './panelSizes';

/** 가운데에 남는 너비 */
const mainOf = (w: number, s: { sidebar: number; right: number }, right: RightMode) =>
  w - s.sidebar - 3 - (right === 'open' ? s.right + 3 : right === 'closed' ? 28 : 0);

describe('fitSides', () => {
  it('keeps the chosen widths while the centre has enough room', () => {
    expect(fitSides(1440, 256, 320, 'open')).toEqual({ sidebar: 256, right: 320 });
    expect(fitSides(960, 256, 320, 'open')).toEqual({ sidebar: 256, right: 320 });
    expect(fitSides(1440, 600, 320, 'open')).toEqual({ sidebar: 600, right: 320 });
  });

  it('leaves the centre its minimum width for any chosen widths and window', () => {
    for (let w = 900; w <= 1600; w += 7)
      for (const side of [160, 256, 420, 600])
        for (const right of [220, 320, 500, 800]) {
          const s = fitSides(w, side, right, 'open');
          expect(mainOf(w, s, 'open'), `${w} ${side} ${right}`).toBeGreaterThanOrEqual(MIN_MAIN);
          expect(s.sidebar).toBeGreaterThanOrEqual(MIN_SIDEBAR);
          expect(s.right).toBeGreaterThanOrEqual(MIN_RIGHT);
          expect(s.sidebar).toBeLessThanOrEqual(side);
          expect(s.right).toBeLessThanOrEqual(right);
        }
    for (let w = 640; w <= 1600; w += 7)
      for (const mode of ['closed', 'overlay'] as const) expect(mainOf(w, fitSides(w, 600, 800, mode), mode)).toBeGreaterThanOrEqual(MIN_MAIN);
  });
});

describe('drag limits', () => {
  it('stop before the centre gets too narrow and do not push the other panel', () => {
    const side = maxSidebar(960, 320, 'open');
    expect(mainOf(960, { sidebar: side, right: 320 }, 'open')).toBe(MIN_MAIN);
    expect(fitSides(960, side, 320, 'open')).toEqual({ sidebar: side, right: 320 });
    const right = maxRight(1200, 256);
    expect(mainOf(1200, { sidebar: 256, right }, 'open')).toBe(MIN_MAIN);
    expect(maxSidebar(2560, 320, 'open')).toBe(600);
    expect(maxRight(2560, 256)).toBe(800);
  });
});

describe('maxBottom', () => {
  it('leaves the editor 160px, or half of a very low window', () => {
    expect(maxBottom(860)).toBe(860 - 24 - 3 - 160);
    expect(maxBottom(628)).toBe(628 - 24 - 3 - 160);
    expect(maxBottom(227)).toBe(100);
    expect(maxBottom(0)).toBe(0);
  });
});
