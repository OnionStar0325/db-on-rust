import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useStableCallback } from '../utils/useStableCallback';

/** 앱 전용 우클릭 메뉴 항목. 'separator' 는 구분선 */
export type MenuItem =
  | 'separator'
  | {
      label: string;
      icon?: React.ComponentType<{ className?: string }>;
      /** 오른쪽에 흐리게 보이는 단축키 안내 */
      shortcut?: string;
      disabled?: boolean;
      /** 위험한 동작 (삭제 표시 등) */
      danger?: boolean;
      onSelect: () => void;
    };

export interface ContextMenuState {
  x: number;
  y: number;
  /** 메뉴 맨 위의 흐린 제목 (클릭한 대상 이름 등) */
  title?: string;
  items: MenuItem[];
}

interface ContextMenuProps extends ContextMenuState {
  onClose: () => void;
}

/**
 * 마우스 위치에 뜨는 메뉴. 화면 밖으로 나가지 않게 위치를 보정하고,
 * 바깥 클릭/Esc/스크롤/창 크기 변경 시 닫는다. ↑↓ Home End 로 항목 이동, Enter 로 실행.
 */
export const ContextMenu: React.FC<ContextMenuProps> = ({ x, y, title, items, onClose }) => {
  const ref = useRef<HTMLDivElement>(null);
  const close = useStableCallback(onClose);
  const [pos, setPos] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos({
      left: Math.max(4, Math.min(x, window.innerWidth - r.width - 4)),
      top: Math.max(4, Math.min(y, window.innerHeight - r.height - 4)),
    });
  }, [x, y]);

  useEffect(() => {
    // 첫 항목에 포커스: 키보드로 바로 고를 수 있게
    ref.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus({ preventScroll: true });
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        close();
      }
    };
    const onScroll = (e: Event) => {
      if (ref.current && !ref.current.contains(e.target as Node)) close();
    };
    // 캡처 단계: 그리드/에디터 단축키보다 먼저 Esc 를 처리
    window.addEventListener('mousedown', onDown, true);
    window.addEventListener('keydown', onKey, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', close);
    window.addEventListener('blur', close);
    return () => {
      window.removeEventListener('mousedown', onDown, true);
      window.removeEventListener('keydown', onKey, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('blur', close);
    };
  }, [close]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
    if (!buttons.length) return;
    const cur = buttons.indexOf(document.activeElement as HTMLButtonElement);
    let next = -1;
    if (e.key === 'ArrowDown') next = (cur + 1) % buttons.length;
    else if (e.key === 'ArrowUp') next = (cur - 1 + buttons.length) % buttons.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = buttons.length - 1;
    else if (e.key === 'Tab') {
      e.preventDefault();
      close();
      return;
    }
    if (next >= 0) {
      e.preventDefault();
      buttons[next].focus();
    }
    e.stopPropagation(); // 메뉴 안의 키 입력이 뒤의 그리드 단축키로 가지 않게
  };

  return (
    <div
      ref={ref}
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
      className="fixed z-[90] min-w-[200px] max-w-[320px] bg-jb-panel border border-jb-border rounded shadow-2xl text-xs text-jb-text py-1 select-none"
    >
      {title && <div className="px-3 py-1 text-[10px] text-jb-muted font-semibold truncate">{title}</div>}
      {items.map((it, i) =>
        it === 'separator' ? (
          <div key={i} role="separator" className="my-1 border-t border-jb-border" />
        ) : (
          <button
            key={i}
            role="menuitem"
            disabled={it.disabled}
            onClick={() => {
              close();
              it.onSelect();
            }}
            className={`w-full flex items-center space-x-2 px-3 py-1 text-left outline-none hover:bg-jb-hover focus-visible:bg-jb-hover disabled:opacity-40 disabled:hover:bg-transparent ${
              it.danger ? 'text-jb-error' : ''
            }`}
          >
            {it.icon ? <it.icon className="w-3.5 h-3.5 shrink-0 text-jb-icon" /> : <span className="w-3.5 shrink-0" />}
            <span className="flex-1 truncate">{it.label}</span>
            {it.shortcut && <span className="pl-3 text-[10px] text-jb-muted">{it.shortcut}</span>}
          </button>
        ),
      )}
    </div>
  );
};

/**
 * 앱 전체에서 브라우저 기본 우클릭 메뉴를 막는다.
 * 텍스트 입력칸, 편집 가능한 영역, 선택된 텍스트 위에서는 복사/붙여넣기를 위해 그대로 둔다.
 * 앱 메뉴를 띄우는 곳은 각자 preventDefault 하므로 여기와 겹치지 않는다.
 */
export const useBlockBrowserContextMenu = () => {
  useEffect(() => {
    const onMenu = (e: MouseEvent) => {
      if (e.defaultPrevented) return;
      const el = e.target as HTMLElement | null;
      if (el?.closest('input, textarea, [contenteditable=""], [contenteditable="true"], .monaco-editor')) return;
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed && el && sel.containsNode(el, true)) return;
      e.preventDefault();
    };
    window.addEventListener('contextmenu', onMenu);
    return () => window.removeEventListener('contextmenu', onMenu);
  }, []);
};
