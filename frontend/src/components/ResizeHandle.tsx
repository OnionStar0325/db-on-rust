import React from 'react';

interface ResizeHandleProps {
  direction: 'horizontal' | 'vertical';
  /** 드래그 시작 이후 포인터 이동량(px): horizontal=x, vertical=y */
  onDrag: (delta: number) => void;
  onDragStart?: () => void;
}

/** 드래그로 인접 패널 크기를 조절하는 구분선 */
export const ResizeHandle: React.FC<ResizeHandleProps> = ({ direction, onDrag, onDragStart }) => {
  const isH = direction === 'horizontal';

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const start = isH ? e.clientX : e.clientY;
    onDragStart?.();
    document.body.style.cursor = isH ? 'col-resize' : 'row-resize';
    document.body.style.userSelect = 'none';

    const move = (ev: PointerEvent) => onDrag((isH ? ev.clientX : ev.clientY) - start);
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      document.body.style.cursor = '';
      document.body.style.userSelect = '';
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  return (
    <div
      onPointerDown={handlePointerDown}
      className={`shrink-0 bg-jb-border hover:bg-jb-accent active:bg-jb-accent transition-colors ${
        isH ? 'w-[3px] cursor-col-resize' : 'h-[3px] cursor-row-resize'
      }`}
    />
  );
};
