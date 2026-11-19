import React, { useEffect, useRef, useState } from 'react';
import { CheckCircle2, History, XCircle } from 'lucide-react';
import { useI18n } from '../i18n';
import { fetchHistory, HistoryEntry, historyTime, sqlOneLine } from '../utils/history';

interface HistoryPaletteProps {
  isOpen: boolean;
  /** 현재 접속 (이 접속의 기록을 보여 준다) */
  connectionId: string | null;
  connectionName: string | null;
  onInsert: (sql: string) => void;
  onDismiss: () => void;
}

/** 실행 기록 팔레트 (검색, 방향키, Enter 로 에디터에 넣기) */
export const HistoryPalette: React.FC<HistoryPaletteProps> = ({ isOpen, connectionId, connectionName, onInsert, onDismiss }) => {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [items, setItems] = useState<HistoryEntry[]>([]);
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (isOpen) {
      setQuery('');
      setCursor(0);
    }
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen || !connectionId) {
      setItems([]);
      return;
    }
    let alive = true;
    const timer = setTimeout(() => {
      fetchHistory(connectionId, query, 200)
        .then((list) => alive && setItems(list))
        .catch(() => alive && setItems([]));
    }, 120);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [isOpen, connectionId, query]);

  useEffect(() => {
    if (cursor >= items.length) setCursor(Math.max(0, items.length - 1));
  }, [items.length, cursor]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [cursor, isOpen]);

  if (!isOpen) return null;

  const pick = (e?: HistoryEntry) => {
    onDismiss();
    if (e) onInsert(e.sql);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    e.stopPropagation();
    switch (e.key) {
      case 'Escape':
        e.preventDefault();
        onDismiss();
        break;
      case 'ArrowDown':
        e.preventDefault();
        setCursor((c) => Math.min(items.length - 1, c + 1));
        break;
      case 'ArrowUp':
        e.preventDefault();
        setCursor((c) => Math.max(0, c - 1));
        break;
      case 'Enter':
        e.preventDefault();
        pick(items[cursor]);
        break;
      default:
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center pt-24 bg-black/40" onMouseDown={onDismiss}>
      <div
        onMouseDown={(e) => e.stopPropagation()}
        className="w-[640px] max-w-[90vw] bg-jb-panel border border-jb-border rounded-lg shadow-2xl text-xs text-jb-text overflow-hidden"
      >
        <div className="flex items-center space-x-2 px-3 py-2 border-b border-jb-border bg-jb-header font-semibold">
          <History className="w-3.5 h-3.5 text-jb-icon" />
          <span>{t('history.paletteTitle')}</span>
          {connectionName && <span className="text-jb-muted font-normal truncate">· {connectionName}</span>}
        </div>
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={t('history.search')}
          className="w-full px-3 py-2 bg-jb-bg border-b border-jb-border font-mono focus:outline-none"
        />
        <div ref={listRef} className="max-h-80 overflow-y-auto">
          {items.length === 0 ? (
            <div className="px-3 py-3 text-jb-muted">{connectionId ? t('history.empty') : t('history.noConnection')}</div>
          ) : (
            items.map((e, idx) => (
              <div
                key={`${e.time_ms}-${idx}`}
                data-idx={idx}
                onClick={() => pick(e)}
                onMouseEnter={() => setCursor(idx)}
                title={e.sql}
                className={`flex items-center gap-2 px-3 py-1.5 cursor-pointer ${idx === cursor ? 'bg-jb-accent/25' : ''}`}
              >
                {e.success ? <CheckCircle2 className="w-3 h-3 shrink-0 text-jb-success" /> : <XCircle className="w-3 h-3 shrink-0 text-jb-error" />}
                <span className="flex-1 min-w-0 truncate font-mono">{sqlOneLine(e.sql)}</span>
                <span className="shrink-0 text-[10px] text-jb-muted font-mono">{historyTime(e.time_ms)}</span>
              </div>
            ))
          )}
        </div>
        <div className="px-3 py-1.5 border-t border-jb-border bg-jb-header text-[10px] text-jb-muted">{t('history.paletteHint')}</div>
      </div>
    </div>
  );
};
