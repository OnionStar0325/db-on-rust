import { describe, expect, it } from 'vitest';
import { limitSuggestWidth } from './suggestWidth';

function fakeEditor(editorWidth: number, contentWidth: number) {
  const widget = { _measureContentWidth: () => contentWidth };
  const editor = {
    getContribution: (id: string) => (id === 'editor.contrib.suggestController' ? { widget: { value: widget } } : null),
    getLayoutInfo: () => ({ width: editorWidth }),
  };
  return { editor, widget };
}

describe('limitSuggestWidth', () => {
  it('caps the measured content width at the editor width ratio', () => {
    const { editor, widget } = fakeEditor(1000, 900);
    expect(limitSuggestWidth(editor, 0.5)).toBe(true);
    expect(widget._measureContentWidth()).toBe(500);
  });

  it('keeps narrower content as measured', () => {
    const { editor, widget } = fakeEditor(1000, 320);
    limitSuggestWidth(editor, 0.5);
    expect(widget._measureContentWidth()).toBe(320);
  });

  it('follows the current editor width', () => {
    const state = { width: 1000 };
    const widget = { _measureContentWidth: () => 900 };
    const editor = { getContribution: () => ({ widget: { value: widget } }), getLayoutInfo: () => ({ width: state.width }) };
    limitSuggestWidth(editor, 0.5);
    state.width = 1600;
    expect(widget._measureContentWidth()).toBe(800);
  });

  it('does nothing when the internal widget shape is missing', () => {
    expect(limitSuggestWidth({ getContribution: () => null }, 0.5)).toBe(false);
    expect(limitSuggestWidth({}, 0.5)).toBe(false);
  });
});
