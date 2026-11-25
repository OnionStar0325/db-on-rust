import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useI18n } from '../i18n';
import { nameMatchRank } from '../utils/nameMatch';

/** Ctrl+O: 컬럼 검색/이동 목록 (결과 그리드, 행 비교 팝업). 부모(relative) 영역을 덮는다 */
interface GotoColumnProps {
  columns: { name: string; type: string }[];
  currentCol: number;
  onPick: (col: number) => void;
  onClose: () => void;
}

export const GotoColumn: React.FC<GotoColumnProps> = ({ columns, currentCol, onPick, onClose }) => {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);

  // 이름 검색은 `_` 를 건너뛸 수 있다 (COL_ABC_DEF 를 colab 으로). 그대로 포함되는 이름을 먼저 보여 준다
  const matches = useMemo(() => {
    const q = query.trim();
    return columns
      .map((c, i) => ({ ...c, i, rank: String(i + 1) === q ? 0 : nameMatchRank(c.name, q) }))
      .filter((c) => c.rank >= 0)
      .sort((a, b) => a.rank - b.rank || a.i - b.i);
  }, [columns, query]);

  useEffect(() => setCursor(0), [query]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-idx="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [cursor]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    e.stopPropagation();
    if (e.key === 'Escape') onClose();
    else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setCursor((c) => Math.min(matches.length - 1, c + 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setCursor((c) => Math.max(0, c - 1));
    } else if (e.key === 'Enter' && matches[cursor]) {
      e.preventDefault();
      onPick(matches[cursor].i);
    }
  };

  return (
    <div className="absolute inset-0 z-40 flex items-start justify-center pt-8 bg-black/30" onMouseDown={onClose}>
      <div
        onMouseDown={(e) => e.stopPropagation()}
        className="w-80 bg-jb-panel border border-jb-border rounded shadow-2xl text-xs text-jb-text overflow-hidden"
      >
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={t('grid.gotoPlaceholder')}
          className="w-full px-3 py-2 bg-jb-bg border-b border-jb-border font-mono focus:outline-none"
        />
        <div ref={listRef} className="max-h-56 overflow-y-auto">
          {matches.length === 0 ? (
            <div className="px-3 py-2 text-jb-muted">{t('grid.gotoNone')}</div>
          ) : (
            matches.map((c, idx) => (
              <div
                key={c.i}
                data-idx={idx}
                onClick={() => onPick(c.i)}
                onMouseEnter={() => setCursor(idx)}
                className={`flex items-center justify-between px-3 py-1.5 cursor-pointer ${
                  idx === cursor ? 'bg-jb-accent/25' : ''
                }`}
              >
                <span className="flex items-center space-x-2 min-w-0">
                  <span className="w-5 text-right text-[10px] text-jb-muted">{c.i + 1}</span>
                  <span className={`font-mono truncate ${c.i === currentCol ? 'text-jb-accent font-semibold' : ''}`}>{c.name}</span>
                </span>
                <span className="ml-2 text-[10px] text-jb-muted truncate">{c.type}</span>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
