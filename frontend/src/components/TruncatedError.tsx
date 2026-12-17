import React, { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';

interface TruncatedErrorProps {
  /** 전체 오류 메시지 */
  text: string;
  className?: string;
}

/** 팝업과 화면 가장자리 사이 여백 (px) */
const EDGE = 8;
/** 마우스가 글줄에서 팝업으로 옮겨 가는 동안 기다리는 시간 (ms) */
const CLOSE_DELAY = 150;

/**
 * 오류 문구를 보이는 너비 안에서 한 줄로 줄여(말줄임) 보여 주고,
 * 마우스를 올리거나 키보드로 포커스하면 전체 메시지를 별도 팝업으로 보여 준다.
 * 팝업은 body 에 그려서 사이드바의 overflow 에 잘리지 않으며, 마우스를 팝업으로 옮기면 남아 있어 문구를 선택·복사할 수 있다.
 */
export const TruncatedError: React.FC<TruncatedErrorProps> = ({ text, className = '' }) => {
  const ref = useRef<HTMLSpanElement>(null);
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
    const maxWidth = Math.min(480, window.innerWidth - EDGE * 2);
    setPos({ left: Math.max(EDGE, Math.min(r.left, window.innerWidth - maxWidth - EDGE)), top: r.bottom + 4, maxWidth });
  };
  const hideSoon = () => {
    cancelClose();
    closeTimer.current = window.setTimeout(() => setPos(null), CLOSE_DELAY);
  };

  useEffect(() => cancelClose, []);
  // 스크롤하면 글줄이 움직이므로 닫는다
  useEffect(() => {
    if (!pos) return;
    const close = () => setPos(null);
    window.addEventListener('scroll', close, true);
    window.addEventListener('resize', close);
    return () => {
      window.removeEventListener('scroll', close, true);
      window.removeEventListener('resize', close);
    };
  }, [pos]);

  return (
    <>
      <span
        ref={ref}
        tabIndex={0}
        data-testid="truncated-error"
        onMouseEnter={show}
        onMouseLeave={hideSoon}
        onFocus={show}
        onBlur={() => setPos(null)}
        onKeyDown={(e) => {
          if (e.key === 'Escape' && pos) {
            e.stopPropagation();
            setPos(null);
          }
        }}
        className={`block min-w-0 truncate outline-none focus-visible:ring-1 focus-visible:ring-jb-accent ${className}`}
      >
        {text}
      </span>
      {pos &&
        createPortal(
          <div
            role="tooltip"
            data-testid="error-tip"
            onMouseEnter={cancelClose}
            onMouseLeave={hideSoon}
            style={{ left: pos.left, top: pos.top, maxWidth: pos.maxWidth }}
            className="fixed z-[1000] max-h-[50vh] overflow-auto px-2 py-1.5 rounded border border-jb-border bg-jb-panel text-jb-text text-[11px] font-mono whitespace-pre-wrap break-words select-text shadow-lg"
          >
            {text}
          </div>,
          document.body,
        )}
    </>
  );
};
