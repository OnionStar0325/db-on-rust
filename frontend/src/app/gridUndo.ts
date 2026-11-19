import { useCallback, useRef, useState } from 'react';
import type { DataValue } from '../types';

/** 적용 전 그리드 변경 묶음 (셀 수정, 추가 행, 삭제 표시) */
export interface GridEdits {
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  newRows: DataValue[][];
  deletedRows: Set<number>;
}

/** 되돌리기 기록 상한 (오래된 것부터 버린다) */
const MAX_STEPS = 200;

/**
 * 그리드 변경 되돌리기(Ctrl+Z) / 다시 실행(Ctrl+Shift+Z).
 * 변경 직전에 `push` 로 지금 상태를 기록한다 (붙여넣기·NULL 채우기처럼 여러 셀을 바꾸는 동작은 한 번만).
 * 상태 값은 바꿀 때마다 새 객체를 만들므로(불변 갱신) 기록은 참조만 보관한다.
 * 적용·되돌리기(Revert)·재실행·탭 전환처럼 변경을 통째로 바꾸면 `reset` 으로 기록을 비운다.
 */
export function useGridUndo(current: GridEdits, restore: (edits: GridEdits) => void) {
  const now = useRef(current);
  now.current = current;
  const undoStack = useRef<GridEdits[]>([]);
  const redoStack = useRef<GridEdits[]>([]);
  // 버튼/메뉴의 사용 가능 여부를 다시 그리기 위한 값
  const [, setVersion] = useState(0);
  const changed = () => setVersion((v) => v + 1);

  const push = useCallback(() => {
    undoStack.current.push(now.current);
    if (undoStack.current.length > MAX_STEPS) undoStack.current.shift();
    redoStack.current = [];
    changed();
  }, []);

  const undo = useCallback(() => {
    const prev = undoStack.current.pop();
    if (!prev) return;
    redoStack.current.push(now.current);
    restore(prev);
    changed();
  }, [restore]);

  const redo = useCallback(() => {
    const next = redoStack.current.pop();
    if (!next) return;
    undoStack.current.push(now.current);
    restore(next);
    changed();
  }, [restore]);

  const reset = useCallback(() => {
    if (undoStack.current.length === 0 && redoStack.current.length === 0) return;
    undoStack.current = [];
    redoStack.current = [];
    changed();
  }, []);

  return { push, undo, redo, reset, canUndo: undoStack.current.length > 0, canRedo: redoStack.current.length > 0 };
}
