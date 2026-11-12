import React, { useState } from 'react';
import { X, Layers, Play } from 'lucide-react';
import { ConnectionProfile } from '../types';
import { useI18n } from '../i18n';

interface MultiDbQueryModalProps {
  isOpen: boolean;
  onClose: () => void;
  connections: ConnectionProfile[];
  currentSql: string;
  onRunMulti: (selectedIds: string[]) => void;
}

export const MultiDbQueryModal: React.FC<MultiDbQueryModalProps> = ({
  isOpen,
  onClose,
  connections,
  currentSql,
  onRunMulti,
}) => {
  const { t } = useI18n();
  const [selected, setSelected] = useState<Record<string, boolean>>({});

  if (!isOpen) return null;

  const toggleSelect = (id: string) => {
    setSelected((prev) => ({ ...prev, [id]: !prev[id] }));
  };

  const handleExecute = () => {
    const ids = Object.keys(selected).filter((id) => selected[id]);
    if (ids.length === 0) return;
    onRunMulti(ids);
    onClose();
  };

  const selectedCount = Object.values(selected).filter(Boolean).length;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-xl shadow-2xl overflow-hidden text-jb-text">
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border bg-jb-header">
          <div className="flex items-center space-x-2">
            <Layers className="w-4 h-4 text-jb-accent" />
            <h3 className="text-sm font-semibold text-jb-text">{t('multi.title')}</h3>
          </div>
          <button onClick={onClose} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3">
          <p className="text-xs text-jb-muted">
            {t('multi.desc')}
          </p>

          <div className="p-2.5 bg-jb-bg border border-jb-border rounded font-mono text-xs text-jb-text max-h-24 overflow-y-auto">
            {currentSql || t('multi.emptySql')}
          </div>

          <div className="space-y-1.5 max-h-52 overflow-y-auto">
            <span className="text-xs font-medium text-jb-text">{t('multi.pickTargets')}</span>
            {connections.map((c) => (
              <label
                key={c.id}
                className="flex items-center justify-between p-2.5 bg-jb-bg border border-jb-border rounded cursor-pointer hover:bg-jb-hover transition"
              >
                <div className="flex items-center space-x-2.5">
                  <input
                    type="checkbox"
                    checked={!!selected[c.id]}
                    onChange={() => toggleSelect(c.id)}
                    className="w-4 h-4 rounded accent-jb-accent"
                  />
                  <span className="text-xs font-medium text-jb-text">{c.name}</span>
                </div>
                <span
                  className="px-2 py-0.5 text-[10px] font-semibold rounded"
                  style={{ backgroundColor: `${c.environment.primary_color}22`, color: c.environment.primary_color }}
                >
                  {typeof c.environment.level === 'string' ? c.environment.level.toUpperCase() : 'CUSTOM'}
                </span>
              </label>
            ))}
          </div>
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-jb-header border-t border-jb-border">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-jb-hover hover:bg-jb-border rounded text-jb-text transition"
          >
            {t('common.cancel')}
          </button>
          <button
            onClick={handleExecute}
            disabled={selectedCount === 0 || !currentSql.trim()}
            className="flex items-center space-x-1 px-4 py-1.5 text-xs bg-jb-accent hover:brightness-110 rounded text-white font-medium transition disabled:opacity-50"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span>{t('multi.run', { n: selectedCount })}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
