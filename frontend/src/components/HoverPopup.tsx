import React, { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';

/** 팝업과 화면 가장자리 사이 여백 (px) */
const EDGE = 8;
/** 마우스가 기준 요소에서 팝업으로 옮겨 가는 동안 기다리는 시간 (ms) */
const CLOSE_DELAY = 150;

/**
 * 마우스를 올리면(또는 포커스하면) 기준 요소 아래에 띄우는 팝업.
 * 팝업은 body 에 그려서 사이드바의 overflow 에 잘리지 않고, 마우스를 팝업으로 옮기면 남아 있어 글을 선택·복사할 수 있다.
 * 스크롤·창 크기 변경·Esc 에 닫힌다.
 */
export function useHoverPopup<T extends HTMLElement>(maxWidth = 480) {
  const ref = useRef<T>(null);
  const closeTimer = useRef<number | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number; maxWidth: number } | null>(null);

  const cancelClose = () => {
    if (closeTimer.current !== null) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
  };
  const show = () => {
    cancelClose();
    const r = ref.current?.getBoundingClientRect();
    if (!r) return;
    const w = Math.min(maxWidth, window.innerWidth - EDGE * 2);
    setPos({ left: Math.max(EDGE, Math.min(r.left, window.innerWidth - w - EDGE)), top: r.bottom + 4, maxWidth: w });
  };
  const hide = () => {
    cancelClose();
    setPos(null);
  };
  const hideSoon = () => {
    cancelClose();
    closeTimer.current = window.setTimeout(() => setPos(null), CLOSE_DELAY);
  };

  useEffect(() => cancelClose, []);
  // 스크롤하면 기준 요소가 움직이므로 닫는다
  useEffect(() => {
    if (!pos) return;
    window.addEventListener('scroll', hide, true);
    window.addEventListener('resize', hide);
    return () => {
      window.removeEventListener('scroll', hide, true);
      window.removeEventListener('resize', hide);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pos]);

  /** Esc 로 닫기 (기준 요소의 onKeyDown 에서 부른다) */
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape' && pos) {
      e.stopPropagation();
      hide();
    }
  };

  const render = (content: React.ReactNode, testId?: string) =>
    pos &&
    createPortal(
      <div
        role="tooltip"
        data-testid={testId}
        onMouseEnter={cancelClose}
        onMouseLeave={hideSoon}
        style={{ left: pos.left, top: pos.top, maxWidth: pos.maxWidth }}
        className="fixed z-[1000] max-h-[50vh] overflow-auto px-2 py-1.5 rounded border border-jb-border bg-jb-panel text-jb-text text-[11px] select-text shadow-lg"
      >
        {content}
      </div>,
      document.body,
    );

  return { ref, open: !!pos, show, hide, hideSoon, onKeyDown, render };
}
