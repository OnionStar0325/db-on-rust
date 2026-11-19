/** 결과 그리드의 컬럼 헤더 메뉴: 정렬, 필터, 너비 (ResultGrid.tsx 에서 분리) */
import React, { useEffect, useRef, useState } from 'react';
import { ArrowDown, ArrowUp, Filter } from 'lucide-react';
import { MessageKey, useI18n } from '../../i18n';
import { FILTER_OPS, FilterOp, FilterSpec, SortDir } from './model';
interface ColumnMenuProps {
  x: number;
  y: number;
  colName: string;
  sort: SortDir | null;
  filter: FilterSpec | null;
  onSort: (dir: SortDir | null) => void;
  onFilter: (f: FilterSpec | null) => void;
  onAutosize: () => void;
  onResetWidth: () => void;
  onClose: () => void;
}

export const ColumnMenu: React.FC<ColumnMenuProps> = ({
  x, y, colName, sort, filter, onSort, onFilter, onAutosize, onResetWidth, onClose,
}) => {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);
  const [op, setOp] = useState<FilterOp>(filter?.op ?? 'contains');
  const [value, setValue] = useState(filter?.value ?? '');
  const [pos, setPos] = useState({ left: x, top: y });

  // 화면 밖으로 나가지 않도록 보정
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos({
      left: Math.max(4, Math.min(x, window.innerWidth - r.width - 4)),
      top: Math.max(4, Math.min(y, window.innerHeight - r.height - 4)),
    });
  }, [x, y]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [onClose]);

  const needsValue = op !== 'isNull' && op !== 'notNull';
  const apply = () => {
    if (needsValue && value === '') onFilter(null);
    else onFilter({ op, value });
    onClose();
  };

  const item = 'w-full flex items-center space-x-2 px-3 py-1.5 text-left hover:bg-jb-hover disabled:opacity-40 disabled:hover:bg-transparent';

  return (
    <div
      ref={ref}
      style={{ left: pos.left, top: pos.top }}
      className="fixed z-50 w-60 bg-jb-panel border border-jb-border rounded shadow-2xl text-xs text-jb-text py-1 select-none"
    >
      <div className="px-3 py-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider truncate">{colName}</div>

      <button className={item} onClick={() => { onSort('asc'); onClose(); }}>
        <ArrowUp className="w-3.5 h-3.5" />
        <span className="flex-1">{t('grid.sortAsc')}</span>
        {sort === 'asc' && <span className="text-jb-accent">●</span>}
      </button>
      <button className={item} onClick={() => { onSort('desc'); onClose(); }}>
        <ArrowDown className="w-3.5 h-3.5" />
        <span className="flex-1">{t('grid.sortDesc')}</span>
        {sort === 'desc' && <span className="text-jb-accent">●</span>}
      </button>
      <button className={item} disabled={!sort} onClick={() => { onSort(null); onClose(); }}>
        <span className="w-3.5" />
        <span>{t('grid.clearSort')}</span>
      </button>

      <div className="my-1 border-t border-jb-border" />

      <div className="px-3 py-1 space-y-1.5">
        <div className="flex items-center space-x-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider">
          <Filter className="w-3 h-3" />
          <span>{t('grid.filter')}</span>
        </div>
        <select
          value={op}
          onChange={(e) => setOp(e.target.value as FilterOp)}
          className="w-full bg-jb-bg border border-jb-border rounded px-1.5 py-1 focus:outline-none focus:border-jb-accent"
        >
          {FILTER_OPS.map((o) => (
            <option key={o} value={o}>
              {t(`grid.op.${o}` as MessageKey)}
            </option>
          ))}
        </select>
        {needsValue && (
          <input
            autoFocus
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') apply();
            }}
            placeholder={t('grid.filterValue')}
            className="w-full bg-jb-bg border border-jb-border rounded px-1.5 py-1 font-mono focus:outline-none focus:border-jb-accent"
          />
        )}
        <div className="flex justify-between">
          <button
            disabled={!filter}
            onClick={() => { onFilter(null); onClose(); }}
            className="px-2 py-1 rounded border border-jb-border hover:bg-jb-hover disabled:opacity-40"
          >
            {t('grid.clearFilter')}
          </button>
          <button onClick={apply} className="px-3 py-1 rounded bg-jb-accent text-white font-semibold hover:opacity-90">
            {t('grid.apply')}
          </button>
        </div>
      </div>

      <div className="my-1 border-t border-jb-border" />

      <button className={item} onClick={() => { onAutosize(); onClose(); }}>
        <span className="w-3.5" />
        <span>{t('grid.autosize')}</span>
      </button>
      <button className={item} onClick={() => { onResetWidth(); onClose(); }}>
        <span className="w-3.5" />
        <span>{t('grid.resetWidth')}</span>
      </button>
      <button
        className={item}
        onClick={() => {
          navigator.clipboard?.writeText(colName);
          onClose();
        }}
      >
        <span className="w-3.5" />
        <span>{t('grid.copyName')}</span>
      </button>
    </div>
  );
};
