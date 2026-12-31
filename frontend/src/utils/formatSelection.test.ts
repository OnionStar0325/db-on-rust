import { describe, expect, it } from 'vitest';
import { fitSelection } from './formatSelection';

describe('fitSelection', () => {
  it('keeps the Oracle statement end line in the first column', () => {
    const selected = 'select a from t\n/\nselect b from t';
    const full = `begin\n    ${selected}`;
    const formatted = 'SELECT A\n  FROM T\n/\n\nSELECT B\n  FROM T';
    expect(fitSelection(full, 10, selected, formatted)).toBe('SELECT A\n      FROM T\n/\n\n    SELECT B\n      FROM T');
  });
});
