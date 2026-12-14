import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useI18n } from '../i18n';
import type { ActionId, Keymap } from '../settings';
import { formatKey } from '../utils/keyLabel';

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
  'newTerminal',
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
        key: formatKey(keymap[id] ?? ''),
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

  /** PageUp/PageDown 한 번에 움직일 항목 수: 목록에 한 번에 보이는 항목 수 (최소 1) */
  const pageSize = (): number => {
    const list = listRef.current;
    const row = list?.querySelector<HTMLElement>('[data-idx]');
    if (!list || !row || row.offsetHeight === 0) return 1;
    return Math.max(1, Math.floor(list.clientHeight / row.offsetHeight) - 1);
  };

  /** 목록에서 끝까지 다 보이는 마지막 항목 번호 (없으면 -1) */
  const lastVisibleIdx = (): number => {
    const list = listRef.current;
    if (!list) return -1;
    const bottom = list.getBoundingClientRect().bottom + 1;
    let idx = -1;
    list.querySelectorAll<HTMLElement>('[data-idx]').forEach((row) => {
      if (row.getBoundingClientRect().bottom <= bottom) idx = Number(row.dataset.idx);
    });
    return idx;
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
      case 'PageDown': {
        // 보이는 페이지의 마지막에서 두 번째 항목으로. 이미 그 자리(또는 아래)면 한 페이지 아래의 같은 자리로
        e.preventDefault();
        if (matches.length === 0) break;
        const last = matches.length - 1;
        const secondLast = lastVisibleIdx() - 1;
        const target = Math.min(last, secondLast > cursor ? secondLast : cursor + Math.max(1, pageSize() - 1));
        setCursor(target);
        // 고른 항목 다음 항목까지 보이게 스크롤해 고른 항목이 페이지의 마지막에서 두 번째에 오게 한다
        requestAnimationFrame(() => listRef.current?.querySelector(`[data-idx="${Math.min(last, target + 1)}"]`)?.scrollIntoView({ block: 'nearest' }));
        break;
      }
      case 'PageUp':
        e.preventDefault();
        setCursor((c) => Math.max(0, c - pageSize()));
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
