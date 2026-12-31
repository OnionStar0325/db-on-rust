import React, { useRef } from 'react';
import { ResizeHandle } from './ResizeHandle';
import type { PaneLeaf, PaneNode } from '../app/paneLayout';

interface EditorPanesProps {
  node: PaneNode;
  /** 창 하나 (에디터 영역) */
  renderPane: (pane: PaneLeaf) => React.ReactNode;
  /** 경계선을 끌어 가지의 자식 비율을 바꿈 */
  onResize: (splitId: string, sizes: number[]) => void;
}

/** 창이 너무 작아지지 않도록 하는 최소 크기 (px) */
const MIN_PANE = 120;

/** 에디터 분할 배치를 그린다: 가지는 가로(row)/세로(col) flex, 자식 사이에 크기 조절 선 */
export const EditorPanes: React.FC<EditorPanesProps> = ({ node, renderPane, onResize }) => {
  const boxRef = useRef<HTMLDivElement>(null);
  const dragStart = useRef<number[]>([]);

  if (node.kind === 'pane') {
    return <div className="flex-1 min-w-0 min-h-0 h-full flex flex-col overflow-hidden overflow-clip">{renderPane(node)}</div>;
  }

  const row = node.dir === 'row';
  // i 번째와 i+1 번째 자식 사이 선을 끌면 두 자식의 비율만 바뀐다
  const drag = (i: number, delta: number) => {
    const box = boxRef.current;
    if (!box) return;
    const total = row ? box.clientWidth : box.clientHeight;
    if (total <= 0) return;
    const start = dragStart.current;
    const pair = start[i] + start[i + 1];
    const min = Math.min(MIN_PANE / total, pair / 2);
    const a = Math.min(pair - min, Math.max(min, start[i] + delta / total));
    const sizes = [...start];
    sizes[i] = a;
    sizes[i + 1] = pair - a;
    onResize(node.id, sizes);
  };

  return (
    <div ref={boxRef} className={`flex-1 min-w-0 min-h-0 h-full flex ${row ? 'flex-row' : 'flex-col'} overflow-hidden overflow-clip`}>
      {node.children.map((child, i) => (
        <React.Fragment key={child.id}>
          {i > 0 && (
            <ResizeHandle
              direction={row ? 'horizontal' : 'vertical'}
              onDragStart={() => (dragStart.current = [...node.sizes])}
              onDrag={(d) => drag(i - 1, d)}
            />
          )}
          <div style={{ flexGrow: node.sizes[i], flexBasis: 0 }} className="min-w-0 min-h-0 flex overflow-hidden overflow-clip">
            <EditorPanes node={child} renderPane={renderPane} onResize={onResize} />
          </div>
        </React.Fragment>
      ))}
    </div>
  );
};
