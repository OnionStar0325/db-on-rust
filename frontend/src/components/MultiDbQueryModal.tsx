import React, { useEffect, useState } from 'react';
import { X, Layers, Check, Search } from 'lucide-react';
import { ConnectionProfile } from '../types';
import { useI18n } from '../i18n';

interface MultiDbQueryModalProps {
  isOpen: boolean;
  onClose: () => void;
  connections: ConnectionProfile[];
  /** 멀티 탭에 지금 지정된 대상 접속 ID (열 때 이 값으로 시작) */
  initialIds: string[];
  /** 선택한 대상 접속 ID (목록 순서) */
  onConfirm: (selectedIds: string[]) => void;
}

/** 멀티 DB 탭의 대상 DB 선택. 탭을 만들 때와 이후 대상 변경에 쓴다. */
export const MultiDbQueryModal: React.FC<MultiDbQueryModalProps> = ({
  isOpen,
  onClose,
  connections,
  initialIds,
  onConfirm,
}) => {
  const { t } = useI18n();
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [filter, setFilter] = useState('');

  // 열 때마다 탭의 현재 대상으로 시작
  useEffect(() => {
    if (!isOpen) return;
    setSelected(Object.fromEntries(initialIds.map((id) => [id, true])));
    setFilter('');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen]);

  if (!isOpen) return null;

  const envOf = (c: ConnectionProfile) =>
    typeof c.environment.level === 'string' ? c.environment.level.toUpperCase() : c.environment.level.custom;
  const q = filter.trim().toLowerCase();
  const shown = connections.filter(
    (c) => !q || c.name.toLowerCase().includes(q) || envOf(c).toLowerCase().includes(q) || (c.group ?? '').toLowerCase().includes(q),
  );
  const allShownSelected = shown.length > 0 && shown.every((c) => selected[c.id]);

  const toggleSelect = (id: string) => setSelected((prev) => ({ ...prev, [id]: !prev[id] }));
  const toggleAllShown = () =>
    setSelected((prev) => ({ ...prev, ...Object.fromEntries(shown.map((c) => [c.id, !allShownSelected])) }));

  const ids = connections.filter((c) => selected[c.id]).map((c) => c.id);

  const handleConfirm = () => {
    if (ids.length === 0) return;
    onConfirm(ids);
    onClose();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-xl shadow-2xl overflow-hidden text-jb-text">
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border bg-jb-header">
          <div className="flex items-center space-x-2">
            <Layers className="w-4 h-4 text-jb-accent" />
            <h3 className="text-sm font-semibold text-jb-text">{t('multi.title')}</h3>
          </div>
          <button onClick={onClose} title={t('common.close')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3">
          <p className="text-xs text-jb-muted">{t('multi.desc')}</p>

          <div className="flex items-center space-x-2">
            <div className="relative flex-1 flex items-center">
              <Search className="absolute left-1.5 w-3.5 h-3.5 text-jb-muted pointer-events-none" />
              <input
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder={t('sidebar.searchPlaceholder')}
                spellCheck={false}
                autoFocus
                className="w-full bg-jb-bg border border-jb-border text-jb-text text-xs rounded pl-6 pr-2 py-1 focus:outline-none focus:border-jb-accent"
              />
            </div>
            <button
              onClick={toggleAllShown}
              disabled={shown.length === 0}
              className="px-2 py-1 text-xs text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40"
            >
              {t(allShownSelected ? 'multi.selectNone' : 'multi.selectAll')}
            </button>
          </div>

          <div className="space-y-1.5 max-h-64 overflow-y-auto">
            <span className="text-xs font-medium text-jb-text">{t('multi.pickTargets')}</span>
            {shown.map((c) => (
              <label
                key={c.id}
                className="flex items-center justify-between p-2.5 bg-jb-bg border border-jb-border rounded cursor-pointer hover:bg-jb-hover transition"
              >
                <div className="flex items-center space-x-2.5 min-w-0">
                  <input
                    type="checkbox"
                    checked={!!selected[c.id]}
                    onChange={() => toggleSelect(c.id)}
                    className="w-4 h-4 rounded accent-jb-accent"
                  />
                  <span className="text-xs font-medium text-jb-text truncate">{c.name}</span>
                </div>
                <span
                  className="px-2 py-0.5 text-[10px] font-semibold rounded shrink-0"
                  style={{ backgroundColor: `${c.environment.primary_color}22`, color: c.environment.primary_color }}
                >
                  {envOf(c)}
                </span>
              </label>
            ))}
            {shown.length === 0 && <div className="text-xs text-jb-muted px-1">{t('sidebar.noMatch')}</div>}
          </div>
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-jb-header border-t border-jb-border">
          <button onClick={onClose} className="px-3 py-1.5 text-xs bg-jb-hover hover:bg-jb-border rounded text-jb-text transition">
            {t('common.cancel')}
          </button>
          <button
            onClick={handleConfirm}
            disabled={ids.length === 0}
            className="flex items-center space-x-1 px-4 py-1.5 text-xs bg-jb-accent hover:brightness-110 rounded text-white font-medium transition disabled:opacity-50"
          >
            <Check className="w-3.5 h-3.5" />
            <span>{t('multi.apply', { n: ids.length })}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
