import { describe, expect, it } from 'vitest';
import { codeOf, commentRanges, isCommentChange, isCommentOnly, syncLinesEdit, type LineEdit, type SideRange } from './sqlCompare';

describe('commentRanges', () => {
  it('finds line and block comments but not symbols inside strings', () => {
    const sql = "SELECT '--x' AS a, \"/*y*/\" -- tail\nFROM t /* note */ WHERE 1=1";
    const r = commentRanges(sql).map((c) => sql.slice(c.start, c.end));
    expect(r).toEqual(['-- tail', '/* note */']);
  });
  it('handles doubled quotes and unterminated block comments', () => {
    expect(commentRanges("SELECT 'it''s -- not' -- yes").length).toBe(1);
    const sql = 'SELECT 1 /* open';
    expect(commentRanges(sql)).toEqual([{ start: 9, end: sql.length }]);
  });
});

describe('isCommentOnly', () => {
  const sql = 'SELECT a -- old note\nFROM t';
  const cm = commentRanges(sql);
  it('is true when every non-space changed char is in a comment', () => {
    const at = sql.indexOf('old');
    expect(isCommentOnly(sql, cm, at, at + 3)).toBe(true);
    expect(isCommentOnly(sql, cm, 0, 0)).toBe(true);
  });
  it('is false when code changed', () => {
    expect(isCommentOnly(sql, cm, 7, 8)).toBe(false);
    expect(isCommentOnly(sql, cm, 7, 12)).toBe(false);
  });
});

/** 편집을 줄 배열에 적용 (테스트용) */
const apply = (lines: string[], e: LineEdit | null): string => {
  const text = lines.join('\n');
  if (!e) return text;
  const off = (l: number, c: number) => lines.slice(0, l - 1).reduce((a, x) => a + x.length + 1, 0) + c - 1;
  return text.slice(0, off(e.startLine, e.startColumn)) + e.text + text.slice(off(e.endLine, e.endColumn));
};

describe('syncLinesEdit', () => {
  it('replaces changed lines', () => {
    const src = ['a', 'B1', 'B2', 'c'];
    const dst = ['a', 'x', 'c'];
    expect(apply(dst, syncLinesEdit(src, { start: 2, endExclusive: 4 }, dst, { start: 2, endExclusive: 3 }))).toBe('a\nB1\nB2\nc');
  });
  it('inserts lines missing on the target, also at the end', () => {
    const src = ['a', 'b', 'c'];
    expect(apply(['a', 'c'], syncLinesEdit(src, { start: 2, endExclusive: 3 }, ['a', 'c'], { start: 2, endExclusive: 2 }))).toBe('a\nb\nc');
    expect(apply(['a', 'b'], syncLinesEdit(src, { start: 3, endExclusive: 4 }, ['a', 'b'], { start: 3, endExclusive: 3 }))).toBe('a\nb\nc');
  });
  it('deletes lines only on the target, also at the end', () => {
    expect(apply(['a', 'x', 'c'], syncLinesEdit(['a', 'c'], { start: 2, endExclusive: 2 }, ['a', 'x', 'c'], { start: 2, endExclusive: 3 }))).toBe('a\nc');
    expect(apply(['a', 'x'], syncLinesEdit(['a'], { start: 2, endExclusive: 2 }, ['a', 'x'], { start: 2, endExclusive: 3 }))).toBe('a');
    expect(apply(['x'], syncLinesEdit([''], { start: 1, endExclusive: 1 }, ['x'], { start: 1, endExclusive: 2 }))).toBe('');
  });
});

describe('commentRanges: special strings', () => {
  const texts = (sql: string) => commentRanges(sql).map((c) => sql.slice(c.start, c.end));
  it('skips Oracle q-quote strings', () => {
    expect(texts("SELECT q'[it's -- x]', nq'{/* y */}', Q'!a--b!' FROM dual -- c")).toEqual(['-- c']);
  });
  it('skips PostgreSQL dollar-quoted strings but not $1 binds', () => {
    expect(texts('SELECT $$a -- x$$, $t$/* y */$t$ -- c')).toEqual(['-- c']);
    expect(texts('SELECT $1 -- c\nFROM t')).toEqual(['-- c']);
  });
});

describe('codeOf', () => {
  it('drops comments and collapses whitespace', () => {
    const sql = 'SELECT a, -- x\n  b /* y */ FROM   t';
    expect(codeOf(sql, commentRanges(sql), 0, sql.length)).toBe('SELECT a, b FROM t');
  });
});

describe('isCommentChange', () => {
  const side = (sql: string, start: number, end: number): SideRange => ({ sql, comments: commentRanges(sql), start, end });
  it('treats an edit inside comments on both sides as a comment change', () => {
    const a = 'SELECT 1 -- old';
    const b = 'SELECT 1 -- new';
    expect(isCommentChange(side(a, 12, 15), side(b, 12, 15))).toBe(true);
    // 줄 주석 끝에 덧붙임
    expect(isCommentChange(side(a, 15, 15), side(b + ' text', 15, 20))).toBe(true);
  });
  it('treats uncommenting or commenting out code as a code change', () => {
    const a = "-- AND f = 'Y'";
    const b = "AND f = 'Y'";
    expect(isCommentChange(side(a, 0, 3), side(b, 0, 0))).toBe(false);
  });
});
