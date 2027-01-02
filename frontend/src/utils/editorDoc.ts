import type { EditorDoc } from '../components/Editor';
import { modelTextIs } from './modelText';

/**
 * 모델에 마지막으로 넣은 EditorDoc. 에디터는 창을 나누거나 닫아 배치가 바뀔 때 새로 만들어지지만 탭의 모델은 그대로 남아 있고,
 * 그 모델에는 EditorDoc 을 넣은 뒤에 입력한 글이 들어 있다. 같은 EditorDoc 을 다시 넣으면 그 글이 옛 글로 덮이므로 한 번만 넣는다.
 * WeakSet(하나만 담는다): 모델이 옛 글을 붙들고 있지 않게 한다.
 */
const applied = new WeakMap<object, WeakSet<EditorDoc>>();

/** 모델별로 에디터를 떠날 때의 커서·선택·스크롤. @monaco-editor/react 는 없어지는 에디터의 것을 처음 열었던 탭의 것으로 저장한다 */
const viewStates = new WeakMap<object, unknown>();

/** 에디터가 없어지거나 다른 탭으로 바뀌기 직전에 부른다 */
export const keepViewState = (editor: any) => {
  const model = editor?.getModel();
  if (model) viewStates.set(model, editor.saveViewState());
};

/** 다른 입력 칸(검색창 등)에 입력 중이 아니면 에디터에 포커스를 준다 */
const focusUnlessTyping = (editor: any) => {
  const active = document.activeElement as HTMLElement | null;
  const typingElsewhere = !!active && !active.closest('.monaco-editor') && (/^(INPUT|TEXTAREA|SELECT)$/.test(active.tagName) || active.isContentEditable);
  if (!typingElsewhere) editor.focus();
};

/**
 * 바깥에서 교체한 내용(탭 전환, 포맷, 빠른 조회)을 에디터의 모델에 넣는다. 실행 취소 기록이 남도록 executeEdits 로 바꾼다.
 * 이미 넣은 doc 이면 글은 두고, 떠날 때의 커서·선택·스크롤로 되돌린다.
 * applying: 넣는 동안 true (그동안의 변경은 상위에 알리지 않는다)
 */
export const applyEditorDoc = (monaco: any, editor: any, doc: EditorDoc, applying: { current: boolean }) => {
  const model = editor?.getModel();
  if (!model) return;
  if (applied.get(model)?.has(doc)) {
    const state = viewStates.get(model);
    if (state) editor.restoreViewState(state);
    // 포커스 창의 에디터만 바로 이어서 입력하게 한다 (다른 창의 doc 은 rev 0 이고 selection 이 없다)
    if (doc.selection || doc.rev > 0) focusUnlessTyping(editor);
    return;
  }
  applied.set(model, new WeakSet([doc]));
  // 탭 전환: 그 탭에서 마지막으로 있던 커서/선택으로 되돌리고 화면에 보이게 한다 (내용이 같아도)
  const restoreSelection = () => {
    const sel = doc.selection;
    if (!sel) return;
    const len = model.getValueLength();
    const clamp = (n: number | undefined, d: number) => Math.max(0, Math.min(len, n ?? d));
    const pos = clamp(sel.offset, 0);
    const start = clamp(sel.start, pos);
    const end = clamp(sel.end, pos);
    // 커서가 선택의 앞에 있으면 끝을 고정점으로 (위로 넓힌 선택)
    const anchor = start === end ? pos : pos === start ? end : start;
    const a = model.getPositionAt(anchor);
    const p = model.getPositionAt(pos);
    editor.setSelection(new monaco.Selection(a.lineNumber, a.column, p.lineNumber, p.column));
    editor.revealPositionInCenterIfOutsideViewport(p);
    // 사이드바·팔레트로 탭을 바꿨으면 그 위치에서 바로 이어서 입력하도록 포커스를 준다
    focusUnlessTyping(editor);
  };
  if (modelTextIs(model, doc.text)) {
    restoreSelection();
    return;
  }
  applying.current = true;
  try {
    const { edit } = doc;
    if (edit && edit.end <= model.getValueLength()) {
      const from = model.getPositionAt(edit.start);
      const until = model.getPositionAt(edit.end);
      const range = new monaco.Range(from.lineNumber, from.column, until.lineNumber, until.column);
      editor.pushUndoStop();
      editor.executeEdits('external', [{ range, text: edit.text, forceMoveMarkers: true }]);
      editor.pushUndoStop();
      // 바뀐 영역을 다시 선택해 두어 연속 포맷/실행이 같은 범위에 적용되게 한다
      const to = model.getPositionAt(edit.start + edit.text.length);
      editor.setSelection(new monaco.Range(from.lineNumber, from.column, to.lineNumber, to.column));
    }
    if (!modelTextIs(model, doc.text)) {
      editor.executeEdits('external', [{ range: model.getFullModelRange(), text: doc.text, forceMoveMarkers: true }]);
      editor.pushUndoStop();
    }
    restoreSelection();
  } finally {
    applying.current = false;
  }
};
