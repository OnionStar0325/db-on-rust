import { describe, expect, it } from 'vitest';
import { maxBottom } from './panelSizes';

describe('maxBottom', () => {
  it('leaves the editor 160px, or half of a very low window', () => {
    expect(maxBottom(860)).toBe(860 - 24 - 3 - 160);
    expect(maxBottom(628)).toBe(628 - 24 - 3 - 160);
    expect(maxBottom(227)).toBe(100);
    expect(maxBottom(0)).toBe(0);
  });
});
