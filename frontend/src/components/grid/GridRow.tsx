/** 결과 그리드의 한 행 (ResultGrid.tsx 에서 분리). props 가 같으면 다시 그리지 않는다 */
import React from 'react';
import type { DataValue, QueryResult } from '../../types';
import { textOf } from '../../utils/dataValue';
import { NULL_VALUE, isApplyKey } from './model';
/** 행이 부르는 그리드 동작. 매 렌더 최신 함수로 바꿔 끼우는 ref 로 넘겨서 행의 props 를 안정적으로 유지한다 */
export interface RowHandlers {
  pickByClick: (row: number, e: React.MouseEvent, fromRowNumber: boolean) => void;
  select: (row: number, col: number, extend?: boolean) => void;
  cellMouseDown: (row: number, col: number, e: React.MouseEvent) => void;
  activeCol: () => number;
  startEdit: (row: number, col: number) => void;
  openCellMenu: (e: React.MouseEvent, row: number, col: number) => void;
  setEditValue: (v: string) => void;
  commitEdit: () => void;
  /** 편집을 확정하고 적용 확인 창을 연다 */
  commitAndApply: () => void;
  cancelEdit: () => void;
}

interface GridRowProps {
  rIdx: number;
  displayIdx: number;
  values: DataValue[];
  columns: QueryResult['columns'];
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  isNew: boolean;
  isDeleted: boolean;
  isPicked: boolean;
  /** 이 행이 선택 행이면 선택 컬럼, 아니면 null */
  activeCol: number | null;
  /** 이 행에서 편집 중인 컬럼, 아니면 null */
  editCol: number | null;
  /** 이 행이 영역 선택 안이면 선택 컬럼 구간 [selFrom, selTo], 아니면 둘 다 null */
  selFrom: number | null;
  selTo: number | null;
  /** 편집 중인 값 (이 행을 편집할 때만 의미 있음) */
  editValue: string;
  pickHint: string;
  h: React.MutableRefObject<RowHandlers>;
  /** 그릴 컬럼 인덱스 (가로 가상 스크롤). 같은 구간이면 같은 배열 객체 */
  visibleCols: number[];
  /** 그리지 않은 왼쪽/오른쪽 컬럼들의 너비 합 (빈 칸으로 채움) */
  leftPad: number;
  rightPad: number;
  /** 접근성: 셀 id 접두사 (aria-activedescendant 가 가리킨다) */
  gridId: string;
  /** 값의 공백을 그대로 보여 준다 (실행 계획의 들여쓰기) */
  preserveSpace?: boolean;
}

/**
 * 결과 그리드의 한 행. props 가 같으면 다시 그리지 않는다.
 * 스크롤로 그리기 구간이 바뀌면 새로 들어온 행만, 선택이 바뀌면 이전/새 선택 행만 다시 그린다.
 */
export const GridRow = React.memo(function GridRow({
  rIdx, displayIdx, values, columns, dirtyCells, isNew, isDeleted, isPicked, activeCol, editCol, selFrom, selTo, editValue,
  pickHint, h, visibleCols, leftPad, rightPad, gridId, preserveSpace = false,
}: GridRowProps) {
  const isActiveRow = activeCol !== null;
  return (
    <tr
      data-row={rIdx}
      data-editing={editCol !== null ? '' : undefined}
      // 접근성: 가상 스크롤로 일부 행만 그리므로 전체에서의 위치를 알린다 (1 = 헤더 행)
      role="row"
      aria-rowindex={displayIdx + 2}
      aria-selected={isPicked || undefined}
      className={`border-b border-jb-border/40 ${
        isDeleted ? 'bg-jb-grid-deleted-bg/30 line-through text-jb-grid-deleted' : isNew ? 'bg-jb-grid-added-bg/30' : isPicked ? 'bg-jb-accent/15' : 'hover:bg-jb-hover/60'
      }`}
    >
      <td
        onClick={(e) => {
          h.current.pickByClick(rIdx, e, true);
          h.current.select(rIdx, h.current.activeCol());
        }}
        title={pickHint}
        role="rowheader"
        aria-colindex={1}
        onContextMenu={(e) => h.current.openCellMenu(e, rIdx, h.current.activeCol())}
        className={`p-1.5 border-r border-jb-border/40 text-center text-[10px] cursor-pointer ${
          isPicked ? 'bg-jb-accent/30 text-jb-text font-bold' : 'bg-jb-panel/30'
        } ${!isPicked && isActiveRow ? 'text-jb-accent font-bold' : !isPicked ? 'text-jb-muted' : ''}`}
      >
        {isNew ? '+' : isDeleted ? '−' : displayIdx + 1}
      </td>
      {leftPad > 0 && <td aria-hidden="true" style={{ padding: 0, border: 0 }} />}
      {visibleCols.map((cIdx) => {
        const cell = values[cIdx] ?? NULL_VALUE;
        const colName = columns[cIdx].name;
        const cellKey = `${rIdx}_${colName}`;
        const isDirty = !isNew && !isDeleted && !!dirtyCells[cellKey];
        const current = isDirty ? dirtyCells[cellKey].current : cell;
        const isActive = activeCol === cIdx;
        const inRange = selFrom !== null && selTo !== null && cIdx >= selFrom && cIdx <= selTo;
        const bg = isActive ? 'bg-jb-accent/10' : inRange ? 'bg-jb-accent/25' : isDirty ? 'bg-jb-grid-edited-bg/40' : '';

        return (
          <td
            key={cIdx}
            data-cell={`${rIdx}_${cIdx}`}
            id={`${gridId}-${rIdx}-${cIdx}`}
            role="gridcell"
            aria-colindex={cIdx + 2}
            aria-selected={isActive || inRange || undefined}
            aria-readonly={isDeleted || undefined}
            // 셀 선택은 mousedown 에서 한다 (드래그로 영역 선택). click 은 비교용 행 선택만 맡는다
            onMouseDown={(e) => h.current.cellMouseDown(rIdx, cIdx, e)}
            onClick={(e) => {
              h.current.pickByClick(rIdx, e, false);
              if (e.ctrlKey || e.metaKey) h.current.select(rIdx, cIdx);
            }}
            onDoubleClick={() => h.current.startEdit(rIdx, cIdx)}
            onContextMenu={(e) => h.current.openCellMenu(e, rIdx, cIdx)}
            className={`p-1.5 border-r border-jb-border/40 overflow-hidden text-ellipsis ${preserveSpace ? 'whitespace-pre' : 'whitespace-nowrap'} cursor-cell ${
              isDirty ? 'text-jb-grid-edited font-semibold' : 'text-jb-text'
            } ${bg} ${isActive ? 'outline outline-2 -outline-offset-2 outline-jb-accent' : ''}`}
          >
            {editCol === cIdx ? (
              <input
                autoFocus
                type="text"
                value={editValue}
                onChange={(e) => h.current.setEditValue(e.target.value)}
                onBlur={() => h.current.commitEdit()}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (isApplyKey(e)) {
                    e.preventDefault();
                    h.current.commitAndApply();
                    return;
                  }
                  if (e.key === 'Enter') h.current.commitEdit();
                  if (e.key === 'Escape') h.current.cancelEdit();
                }}
                className="w-full bg-jb-panel border border-jb-accent px-1 py-0.5 rounded text-white font-mono text-[11px] focus:outline-none"
              />
            ) : current.type === 'Null' ? (
              <span className="text-jb-muted italic text-[10px]">null</span>
            ) : (
              // 툴팁(전체 값)은 마우스를 올렸을 때 붙인다 (그리드 onMouseOver). 모든 셀에 값 사본을 두지 않기 위해
              <span>{textOf(current)}</span>
            )}
          </td>
        );
      })}
      {rightPad > 0 && <td aria-hidden="true" style={{ padding: 0, border: 0 }} />}
    </tr>
  );
});
