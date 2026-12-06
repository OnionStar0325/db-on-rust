import { describe, expect, it } from 'vitest';
import { formatKey, formatKeysInText } from './keyLabel';

describe('formatKey', () => {
  it('keeps the keymap text on Windows/Linux', () => {
    expect(formatKey('Ctrl+Enter', false)).toBe('Ctrl+Enter');
  });
  it('uses Mac symbols in the macOS modifier order', () => {
    expect(formatKey('Ctrl+Enter', true)).toBe('⌘↩');
    expect(formatKey('Ctrl+Shift+P', true)).toBe('⇧⌘P');
    expect(formatKey('Ctrl+Alt+Shift+E', true)).toBe('⌥⇧⌘E');
    expect(formatKey('Alt+Shift+Up', true)).toBe('⌥⇧↑');
    expect(formatKey('F2', true)).toBe('F2');
    expect(formatKey('Ctrl+\\', true)).toBe('⌘\\');
  });
});

describe('formatKeysInText', () => {
  it('replaces shortcuts inside sentences on macOS only', () => {
    expect(formatKeysInText('선택 행 복제 (Ctrl+D)', true)).toBe('선택 행 복제 (⌘D)');
    expect(formatKeysInText('Tab: 다음 입력 칸 · Ctrl+Enter: 실행 · Esc: 닫기', true)).toBe('Tab: 다음 입력 칸 · ⌘↩: 실행 · Esc: 닫기');
    expect(formatKeysInText('현재 차이를 오른쪽으로 복사 (Alt+→)', true)).toBe('현재 차이를 오른쪽으로 복사 (⌥→)');
    expect(formatKeysInText('Ctrl+클릭: 행 선택 추가 · Shift+클릭: 범위 선택', true)).toBe('⌘+클릭: 행 선택 추가 · ⇧+클릭: 범위 선택');
    expect(formatKeysInText('실행 (Ctrl+Enter)', false)).toBe('실행 (Ctrl+Enter)');
  });
  it('leaves words that only look like keys alone', () => {
    expect(formatKeysInText('Shift 키', true)).toBe('Shift 키');
    expect(formatKeysInText('Ctrl+Shift+F10, F2', true)).toBe('⇧⌘F10, F2');
  });
});
