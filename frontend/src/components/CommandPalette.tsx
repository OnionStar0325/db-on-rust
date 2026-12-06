import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useI18n } from '../i18n';
import type { ActionId, Keymap } from '../settings';

/** 명령 팔레트에 보일 앱 동작 (에디터 안에서만 쓰는 편집 동작은 빼고) */
export const PALETTE_ACTIONS: ActionId[] = [
  'compareQueries',
  'run',
  'runNewResult',
  'runScript',
  'explain',
  'cancel',
  'format',
  'newTab',
  'closeTab',
  'switchTab',
  'switchConnection',
  'queryHistory',
  'toggleColumnMode',
  'settings',
];

interface CommandPaletteProps {
  isOpen: boolean;
  keymap: Keymap;
  onRun: (id: ActionId) => void;
  onDismiss: () => void;
}

/** 명령 팔레트 (Ctrl+Shift+P): 앱 동작을 이름으로 찾아 실행한다 */
export const CommandPalette: React.FC<CommandPaletteProps> = ({ isOpen, keymap, onRun, onDismiss }) => {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  // 닫을 때 포커스를 돌려줄 곳 (에디터 등)
  const returnFocus = useRef<HTMLElement | null>(null);

  const items = useMemo(
    () =>
      PALETTE_ACTIONS.map((id) => ({
        id,
        label: id === 'compareQueries' ? t('palette.compareEmpty') : t(`keymap.action.${id}` as any),
        key: keymap[id] ?? '',
      })),
    [keymap, t],
  );
  const matches = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return items.filter((x) => words.every((w) => x.label.toLowerCase().includes(w) || x.id.toLowerCase().includes(w)));
  }, [items, query]);

  useEffect(() => {
    if (isOpen) {
      returnFocus.current = document.activeElement as HTMLElement | null;
      setQuery('');
      setCursor(0);
    }
  }, [isOpen]);
  useEffect(() => {
    if (cursor >= matches.length) setCursor(Math.max(0, matches.length - 1));
  }, [matches.length, cursor]);
  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [cursor, isOpen]);

  if (!isOpen) return null;

  const dismiss = () => {
    onDismiss();
    returnFocus.current?.focus?.();
  };
  const pick = (id?: ActionId) => {
    dismiss();
    if (id) onRun(id);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    e.stopPropagation();
    switch (e.key) {
      case 'Escape':
        e.preventDefault();
        dismiss();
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
        pick(matches[cursor]?.id);
        break;
      default:
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center pt-24 bg-black/40" onMouseDown={dismiss}>
      <div
        role="dialog"
        aria-label={t('palette.title')}
        onMouseDown={(e) => e.stopPropagation()}
        className="w-[480px] max-w-[90vw] bg-jb-panel border border-jb-border rounded-lg shadow-2xl text-xs text-jb-text overflow-hidden"
      >
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={t('palette.search')}
          aria-label={t('palette.search')}
          className="w-full px-3 py-2 bg-jb-bg border-b border-jb-border focus:outline-none"
        />
        <div ref={listRef} role="listbox" className="max-h-72 overflow-y-auto">
          {matches.length === 0 ? (
            <div className="px-3 py-3 text-jb-muted">{t('palette.empty')}</div>
          ) : (
            matches.map((item, idx) => (
              <div
                key={item.id}
                data-idx={idx}
                data-action={item.id}
                role="option"
                aria-selected={idx === cursor}
                onClick={() => pick(item.id)}
                onMouseEnter={() => setCursor(idx)}
                className={`flex items-center justify-between gap-3 px-3 py-1.5 cursor-pointer ${idx === cursor ? 'bg-jb-accent/25' : ''}`}
              >
                <span className="truncate">{item.label}</span>
                {item.key && <span className="shrink-0 font-mono text-jb-muted">{item.key}</span>}
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
