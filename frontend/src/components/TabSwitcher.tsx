import React, { useEffect, useMemo, useRef, useState } from 'react';
import { FileCode } from 'lucide-react';
import { useI18n } from '../i18n';
import { comboFromEvent } from '../settings/keymap';
import { tabLabel } from '../app/helpers';
import { isMac } from '../utils/keyLabel';
import { TabItem } from './TabBar';

/** 탭 닫기 키 표기: macOS 는 ⌘⌫ (Mac 키보드에는 앞으로 지우기 키가 없다) */
const DEL_KEY = isMac() ? 'Ctrl+Backspace' : 'Delete';

interface TabSwitcherProps {
  isOpen: boolean;
  /** 최근 사용 순으로 정렬된 탭 (첫 번째가 현재 탭) */
  tabs: TabItem[];
  activeId: string;
  /** 이 단축키를 다시 누르면 다음 항목으로 이동 (IDE 의 Recent Files 처럼) */
  switchKey: string;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onDismiss: () => void;
  /** Shift+클릭 / Shift+Enter: 그 탭을 오른쪽 새 창에 연다 */
  onOpenInPane?: (id: string) => void;
  /** Shift+Delete: 그 탭이 있는 창을 닫는다 (탭은 이웃 창으로). 창이 하나면 없다 */
  onClosePane?: (id: string) => void;
}

/** Ctrl+E: 열린 탭 목록 팝업 (검색, 방향키, Enter 로 전환, Delete 로 닫기) */
export const TabSwitcher: React.FC<TabSwitcherProps> = ({ isOpen, tabs, activeId, switchKey, onSelect, onClose, onDismiss, onOpenInPane, onClosePane }) => {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);

  const matches = useMemo(() => {
    const q = query.trim().toLowerCase();
    return tabs.filter(
      (x) => !q || x.name.toLowerCase().includes(q) || x.preview.toLowerCase().includes(q) || x.connectionName.toLowerCase().includes(q),
    );
  }, [tabs, query]);

  // 열릴 때: 검색어 초기화, 기본 선택은 직전에 쓰던 탭(두 번째 항목)
  useEffect(() => {
    if (isOpen) {
      setQuery('');
      setCursor(tabs.length > 1 ? 1 : 0);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen) setCursor(0);
  }, [isOpen]);

  useEffect(() => {
    if (cursor >= matches.length) setCursor(Math.max(0, matches.length - 1));
  }, [matches.length, cursor]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [cursor, isOpen]);

  if (!isOpen) return null;

  const pick = (item?: TabItem, inPane = false) => {
    if (item) {
      if (inPane && onOpenInPane) onOpenInPane(item.id);
      else onSelect(item.id);
    }
    onDismiss();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    e.stopPropagation();
    const combo = comboFromEvent(e.nativeEvent);
    if (combo && combo === switchKey) {
      e.preventDefault();
      setCursor((c) => (matches.length ? (c + 1) % matches.length : 0));
      return;
    }
    // macOS: Mac 키보드에는 앞으로 지우기(Delete) 키가 없어 ⌘⌫ / ⇧⌘⌫ 도 Delete 로 받는다. ⌘ 없는 ⌫ 은 검색어 지우기
    const key = e.key === 'Backspace' && e.metaKey ? 'Delete' : e.key;
    switch (key) {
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
      case 'Delete':
        // Shift+Delete: 그 탭의 창 닫기 (검색 중에도 동작)
        if (e.shiftKey && matches[cursor] && onClosePane) {
          e.preventDefault();
          onClosePane(matches[cursor].id);
          break;
        }
        if (matches[cursor] && query === '') {
          e.preventDefault();
          onClose(matches[cursor].id);
        }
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
        <div className="px-3 py-2 border-b border-jb-border bg-jb-header font-semibold">{t('tab.switcher.title')}</div>
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={t('tab.switcher.search')}
          className="w-full px-3 py-2 bg-jb-bg border-b border-jb-border font-mono focus:outline-none"
        />
        <div ref={listRef} className="max-h-72 overflow-y-auto">
          {matches.length === 0 ? (
            <div className="px-3 py-3 text-jb-muted">{t('tab.switcher.empty')}</div>
          ) : (
            matches.map((tab, idx) => (
              <div
                key={tab.id}
                data-idx={idx}
                onClick={(e) => pick(tab, e.shiftKey)}
                onMouseEnter={() => setCursor(idx)}
                className={`flex items-center justify-between px-3 py-2 cursor-pointer ${idx === cursor ? 'bg-jb-accent/25' : ''}`}
              >
                <div className="min-w-0 flex items-center space-x-2">
                  <FileCode className="w-3.5 h-3.5 text-jb-accent shrink-0" />
                  <div className="min-w-0">
                    <div className="flex items-center space-x-1.5">
                      <span className={`font-semibold truncate ${tab.id === activeId ? 'text-jb-accent' : ''}`}>{tabLabel(tab.name, tab.table)}</span>
                      {tab.dirty && <span className="text-jb-warn text-[10px]">●</span>}
                    </div>
                    <div className="text-[10px] text-jb-muted font-mono truncate">{tab.preview || '—'}</div>
                  </div>
                </div>
                <span className="ml-3 flex items-center space-x-1 shrink-0 text-[10px] text-jb-muted">
                  <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: tab.color }} />
                  <span className="truncate max-w-[120px]">{tab.connectionName}</span>
                </span>
              </div>
            ))
          )}
        </div>
        <div className="px-3 py-1.5 border-t border-jb-border bg-jb-header text-[10px] text-jb-muted">
          {t('tab.switcher.hint', { key: switchKey, del: DEL_KEY })}
          {onClosePane && ` · ${t('tab.switcher.closePaneHint', { del: DEL_KEY })}`}
        </div>
      </div>
    </div>
  );
};
