import { describe, expect, it } from 'vitest';
import { nameMatchRank } from './nameMatch';

describe('nameMatchRank', () => {
  it('skips underscores in the column name', () => {
    expect(nameMatchRank('COL_ABC_DEF', 'abc')).toBe(0);
    expect(nameMatchRank('COL_ABC_DEF', 'col_ab')).toBe(0);
    expect(nameMatchRank('COL_ABC_DEF', 'colab')).toBe(1);
    expect(nameMatchRank('COL_ABC_DEF', 'olab')).toBe(1);
    expect(nameMatchRank('COL_ABC_DEF', 'CABCD')).toBe(-1);
    expect(nameMatchRank('COL_ABC_DEF', 'cdef')).toBe(1);
    expect(nameMatchRank('COL_ABC_DEF', 'xyz')).toBe(-1);
    expect(nameMatchRank('COL_ABC_DEF', '')).toBe(0);
    expect(nameMatchRank('COL_ABC_DEF', '_')).toBe(0);
  });
});
