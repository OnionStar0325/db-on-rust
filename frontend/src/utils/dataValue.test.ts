import { describe, expect, it } from 'vitest';
import { parseEdited, textOf, valuesEqual } from './dataValue';

describe('parseEdited', () => {
  it('empty input is NULL', () => {
    expect(parseEdited('  ', { type: 'Text', value: 'x' })).toEqual({ type: 'Null' });
  });

  it('keeps the original type: text stays text, numbers stay numbers', () => {
    expect(parseEdited('007', { type: 'Text', value: 'a' })).toEqual({ type: 'Text', value: '007' });
    expect(parseEdited('7', { type: 'Int', value: 1 })).toEqual({ type: 'Int', value: 7 });
    expect(parseEdited('7.5', { type: 'Int', value: 1 })).toEqual({ type: 'Float', value: 7.5 });
    expect(parseEdited('abc', { type: 'Int', value: 1 })).toEqual({ type: 'Text', value: 'abc' });
  });

  it('booleans and JSON', () => {
    expect(parseEdited('TRUE', { type: 'Bool', value: false })).toEqual({ type: 'Bool', value: true });
    expect(parseEdited('{"a":1}', { type: 'Json', value: {} })).toEqual({ type: 'Json', value: { a: 1 } });
    expect(parseEdited('{bad', { type: 'Json', value: {} })).toEqual({ type: 'Text', value: '{bad' });
  });

  it('a former NULL guesses numbers', () => {
    expect(parseEdited('12', { type: 'Null' })).toEqual({ type: 'Int', value: 12 });
  });
});

describe('valuesEqual / textOf', () => {
  it('compares by displayed text, NULL only equals NULL', () => {
    expect(valuesEqual({ type: 'Int', value: 1 }, { type: 'Text', value: '1' })).toBe(true);
    expect(valuesEqual({ type: 'Null' }, { type: 'Text', value: '' })).toBe(false);
    expect(valuesEqual({ type: 'Null' }, { type: 'Null' })).toBe(true);
  });

  it('JSON is shown as compact JSON', () => {
    expect(textOf({ type: 'Json', value: { a: [1, 2] } })).toBe('{"a":[1,2]}');
  });
});

describe('special floating-point values', () => {
  it('negative zero is shown and differs from zero', () => {
    expect(textOf({ type: 'Float', value: -0 })).toBe('-0');
    expect(parseEdited('-0', { type: 'Float', value: 1 })).toEqual({ type: 'Float', value: -0 });
    expect(parseEdited('-0', { type: 'Int', value: 1 })).toEqual({ type: 'Int', value: 0 });
  });

  it('infinity is sent as text, not as a JSON null', () => {
    for (const s of ['Infinity', '-Infinity', 'NaN']) expect(parseEdited(s, { type: 'Float', value: 1 })).toEqual({ type: 'Text', value: s });
  });
});
