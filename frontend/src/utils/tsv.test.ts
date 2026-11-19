import { describe, expect, it } from 'vitest';
import { parseTsv } from './tsv';

describe('parseTsv', () => {
  it('splits rows and columns (CRLF, trailing newline ignored)', () => {
    expect(parseTsv('a\tb\r\nc\td\r\n')).toEqual([
      ['a', 'b'],
      ['c', 'd'],
    ]);
  });

  it('single value', () => {
    expect(parseTsv('x')).toEqual([['x']]);
  });

  it('quoted fields keep tabs, newlines and doubled quotes', () => {
    expect(parseTsv('"a\tb"\t"he said ""hi"""\n"multi\nline"\t')).toEqual([
      ['a\tb', 'he said "hi"'],
      ['multi\nline', ''],
    ]);
  });

  it('a quote that does not close the field is plain text', () => {
    expect(parseTsv('"abc"def\tz')).toEqual([['"abc"def', 'z']]);
  });

  it('empty fields and empty lines', () => {
    expect(parseTsv('\t\n')).toEqual([['', '']]);
    expect(parseTsv('a\n\nb')).toEqual([['a'], [''], ['b']]);
  });
});
