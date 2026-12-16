import { describe, expect, it } from 'vitest';
import { readableTextOn } from './readableText';

describe('readableTextOn', () => {
  it('picks the label color with more contrast on environment colors', () => {
    expect(readableTextOn('#E53935')).toBe('#ffffff');
    expect(readableTextOn('#FFB300')).toBe('#1e1f22');
    expect(readableTextOn('#4CAF50')).toBe('#1e1f22');
    expect(readableTextOn('#9E9E9E')).toBe('#1e1f22');
    expect(readableTextOn('#336fe6')).toBe('#ffffff');
  });
  it('falls back to white for unknown values', () => {
    expect(readableTextOn('red')).toBe('#ffffff');
  });
});
