import React, { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { ChevronDown, Plus, SquareTerminal, Trash2, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { formatKey } from '../utils/keyLabel';
import {
  ShellInfo,
  attach,
  closeSession,
  fitSession,
  getSnapshot,
  setActive,
  subscribe,
} from '../terminal/terminalStore';

interface TerminalPanelProps {
  /** 서버가 알려 준 셸 목록 (없으면 빈 배열) */
  shells: ShellInfo[];
  /** 새 터미널에 쓸 셸 ID (설정의 기본 셸, 없으면 서버 기본 셸) */
  defaultShellId: string | null;
  /** 새 터미널을 연다 (shellId 가 없으면 기본 셸) */
  onNew: (shellId?: string) => void;
  /** 새 터미널 단축키 (툴팁) */
  newKey: string;
}

/**
 * 하단 패널의 터미널 탭: 터미널 목록(탭)과 보고 있는 터미널 화면.
 * 세션과 셸 연결은 terminalStore 에 있으므로 이 컴포넌트를 다시 그려도 셸은 그대로다.
 */
export const TerminalPanel: React.FC<TerminalPanelProps> = ({ shells, defaultShellId, onNew, newKey }) => {
  const { t } = useI18n();
  const { sessions, activeId } = useSyncExternalStore(subscribe, getSnapshot);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  // 보고 있는 터미널 화면을 붙이고 포커스한다
  useEffect(() => {
    if (activeId && bodyRef.current) attach(activeId, bodyRef.current, true);
    else bodyRef.current?.replaceChildren();
  }, [activeId]);

  // 패널 크기가 바뀌면 행·열 수를 맞춘다
  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => fitSession(getSnapshot().activeId));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    if (!menu) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) setMenu(false);
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [menu]);

  const newLabel = newKey ? `${t('terminal.new')} (${formatKey(newKey)})` : t('terminal.new');

  return (
    <>
      <div className="h-7 bg-jb-panel border-b border-jb-border flex items-center justify-between px-1 text-[11px]">
        <div role="tablist" aria-label={t('terminal.list')} className="flex items-center h-full min-w-0 overflow-x-auto overflow-y-hidden">
          {sessions.map((s) => {
            const active = s.id === activeId;
            const ended = s.exitCode !== undefined || !!s.error;
            return (
              <div
                key={s.id}
                role="tab"
                aria-selected={active}
                tabIndex={0}
                onClick={() => setActive(s.id)}
                onKeyDown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), setActive(s.id))}
                onAuxClick={(e) => e.button === 1 && closeSession(s.id)}
                title={ended ? t('terminal.ended', { name: s.title }) : s.title}
                className={`group shrink-0 flex items-center gap-1.5 pl-2 pr-1 h-full border-r border-jb-border cursor-default focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent ${
                  active ? 'bg-jb-bg text-jb-text border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text hover:bg-jb-hover'
                }`}
              >
                <SquareTerminal className="w-3.5 h-3.5 text-jb-icon" />
                <span className={`max-w-[160px] truncate ${ended ? 'line-through opacity-70' : ''}`}>{s.title}</span>
                <button
                  type="button"
                  aria-label={t('terminal.close', { name: s.title })}
                  title={t('terminal.close', { name: s.title })}
                  onClick={(e) => {
                    e.stopPropagation();
                    closeSession(s.id);
                  }}
                  className={`p-0.5 rounded text-jb-muted ${active ? '' : 'opacity-0'} group-hover:opacity-100 focus-visible:opacity-100 hover:bg-jb-hover hover:text-jb-text`}
                >
                  <X className="w-3 h-3" />
                </button>
              </div>
            );
          })}
        </div>
        <div className="flex items-center gap-0.5 shrink-0 pl-1">
          <button
            type="button"
            title={newLabel}
            aria-label={newLabel}
            onClick={() => onNew()}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
          <div ref={menuRef} className="relative">
            <button
              type="button"
              title={t('terminal.pickShell')}
              aria-label={t('terminal.pickShell')}
              aria-haspopup="menu"
              aria-expanded={menu}
              disabled={shells.length === 0}
              onClick={() => setMenu((v) => !v)}
              className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
            >
              <ChevronDown className="w-3.5 h-3.5" />
            </button>
            {menu && (
              <div role="menu" className="absolute right-0 top-full mt-1 z-30 min-w-52 bg-jb-panel border border-jb-border rounded shadow-2xl py-1 text-xs text-jb-text">
                {shells.map((s) => (
                  <button
                    key={s.id}
                    role="menuitem"
                    title={[s.path, ...s.args].join(' ')}
                    onClick={() => {
                      setMenu(false);
                      onNew(s.id);
                    }}
                    className="w-full flex items-center justify-between gap-3 text-left px-3 py-1.5 hover:bg-jb-hover"
                  >
                    <span>{s.name}</span>
                    {s.id === defaultShellId && <span className="text-[10px] text-jb-muted">{t('terminal.default')}</span>}
                  </button>
                ))}
              </div>
            )}
          </div>
          <button
            type="button"
            title={t('terminal.kill')}
            aria-label={t('terminal.kill')}
            disabled={!activeId}
            onClick={() => activeId && closeSession(activeId)}
            className="p-1 text-jb-muted hover:text-jb-error hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>
      <div className="relative flex-1 min-h-0 bg-jb-bg">
        {/* 터미널 화면 (xterm). 키 입력은 셸로 가므로 전역 단축키는 앱 단축키만 받는다 (useGlobalShortcuts) */}
        <div ref={bodyRef} data-terminal className="absolute inset-0 pl-2 pt-1 select-text" />
        {sessions.length === 0 && (
          <div className="absolute inset-0 flex items-center justify-center text-[11px] text-jb-muted">
            {t('terminal.empty', { key: formatKey(newKey) })}
          </div>
        )}
      </div>
    </>
  );
};
