import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Database } from 'lucide-react';
import { useI18n } from '../i18n';
import { comboFromEvent } from '../settings/keymap';
import type { ConnectionProfile } from '../types';
import { dbKindFromUrl } from '../utils/dbKind';

interface ConnectionSwitcherProps {
  isOpen: boolean;
  /** 등록된 접속 (사이드바와 같은 순서) */
  connections: ConnectionProfile[];
  currentId: string | null;
  /** 이 단축키를 다시 누르면 다음 항목으로 이동 */
  switchKey: string;
  onSelect: (conn: ConnectionProfile) => void;
  /** Shift+클릭 / Shift+Enter: 그 접속의 탭을 오른쪽 새 창에 연다 */
  onOpenInPane?: (conn: ConnectionProfile) => void;
  onDismiss: () => void;
}

const levelOf = (c: ConnectionProfile) => {
  const lv = c.environment.level;
  return (typeof lv === 'string' ? lv : lv.custom).toUpperCase();
};

/** 접속 선택 팔레트 (검색, 방향키, Enter 로 접속 전환) */
export const ConnectionSwitcher: React.FC<ConnectionSwitcherProps> = ({
  isOpen, connections, currentId, switchKey, onSelect, onDismiss, onOpenInPane,
}) => {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);

  // 접속 URL 은 비밀번호를 담을 수 있으므로 검색·표시에 쓰지 않는다 (DB 종류만 표시)
  const matches = useMemo(() => {
    const q = query.trim().toLowerCase();
    return connections.filter(
      (c) =>
        !q ||
        c.name.toLowerCase().includes(q) ||
        (c.group ?? '').toLowerCase().includes(q) ||
        levelOf(c).toLowerCase().includes(q) ||
        dbKindFromUrl(c.connection_url).includes(q),
    );
  }, [connections, query]);

  // 열릴 때: 검색어 초기화, 기본 선택은 지금 접속
  useEffect(() => {
    if (isOpen) {
      setQuery('');
      setCursor(Math.max(0, connections.findIndex((c) => c.id === currentId)));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen]);

  useEffect(() => {
    if (cursor >= matches.length) setCursor(Math.max(0, matches.length - 1));
  }, [matches.length, cursor]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [cursor, isOpen]);

  if (!isOpen) return null;

  const pick = (item?: ConnectionProfile, inPane = false) => {
    onDismiss();
    if (item) {
      if (inPane && onOpenInPane) onOpenInPane(item);
      else onSelect(item);
    }
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    e.stopPropagation();
    const combo = comboFromEvent(e.nativeEvent);
    if (combo && combo === switchKey) {
      e.preventDefault();
      setCursor((c) => (matches.length ? (c + 1) % matches.length : 0));
      return;
    }
    switch (e.key) {
      case 'Escape':
        e.preventDefault();
        onDismiss();
        break;
      case 'ArrowDown':
        e.preventDefault();
        setCursor((c) => Math.min(matches.length - 1, c + 1));
        break;
      case 'ArrowUp':
        e.preventDefault();
        setCursor((c) => Math.max(0, c - 1));
        break;
      case 'Enter':
        e.preventDefault();
        pick(matches[cursor], e.shiftKey);
        break;
      default:
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center pt-24 bg-black/40" onMouseDown={onDismiss}>
      <div
        onMouseDown={(e) => e.stopPropagation()}
        className="w-[480px] max-w-[90vw] bg-jb-panel border border-jb-border rounded-lg shadow-2xl text-xs text-jb-text overflow-hidden"
      >
        <div className="px-3 py-2 border-b border-jb-border bg-jb-header font-semibold">{t('conn.switcher.title')}</div>
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={t('conn.switcher.search')}
          className="w-full px-3 py-2 bg-jb-bg border-b border-jb-border font-mono focus:outline-none"
        />
        <div ref={listRef} className="max-h-72 overflow-y-auto">
          {matches.length === 0 ? (
            <div className="px-3 py-3 text-jb-muted">{t('conn.switcher.empty')}</div>
          ) : (
            matches.map((c, idx) => (
              <div
                key={c.id}
                data-idx={idx}
                onClick={(e) => pick(c, e.shiftKey)}
                onMouseEnter={() => setCursor(idx)}
                className={`flex items-center justify-between px-3 py-2 cursor-pointer ${idx === cursor ? 'bg-jb-accent/25' : ''}`}
              >
                <div className="min-w-0 flex items-center space-x-2">
                  <Database className="w-3.5 h-3.5 text-jb-icon shrink-0" />
                  <div className="min-w-0">
                    <div className={`font-semibold truncate ${c.id === currentId ? 'text-jb-accent' : ''}`}>{c.name}</div>
                    <div className="text-[10px] text-jb-muted truncate">
                      {dbKindFromUrl(c.connection_url)}
                      {c.group ? ` · ${c.group}` : ''}
                      {c.read_only ? ` · ${t('conn.switcher.readOnly')}` : ''}
                    </div>
                  </div>
                </div>
                {/* 환경 색은 접속 대상 표시에만 쓴다 */}
                <span className="ml-3 flex items-center space-x-1 shrink-0 text-[10px] text-jb-muted">
                  <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: c.environment.primary_color }} />
                  <span>{levelOf(c)}</span>
                </span>
              </div>
            ))
          )}
        </div>
        <div className="px-3 py-1.5 border-t border-jb-border bg-jb-header text-[10px] text-jb-muted">
          {t('conn.switcher.hint', { key: switchKey })}
        </div>
      </div>
    </div>
  );
};
