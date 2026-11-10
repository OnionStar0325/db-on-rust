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
      <div className="bg-slate-800 border border-slate-700 rounded-lg w-full max-w-xl shadow-2xl overflow-hidden">
        <div className="flex items-center justify-between px-4 py-3 border-b border-slate-700 bg-slate-850">
          <div className="flex items-center space-x-2">
            <Layers className="w-4 h-4 text-purple-400" />
            <h3 className="text-sm font-semibold text-slate-100">{t('multi.title')}</h3>
          </div>
          <button onClick={onClose} className="p-1 text-slate-400 hover:text-white rounded hover:bg-slate-700">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3">
          <p className="text-xs text-slate-400">
            {t('multi.desc')}
          </p>

          <div className="p-2.5 bg-slate-900 border border-slate-700 rounded font-mono text-xs text-slate-300 max-h-24 overflow-y-auto">
            {currentSql || t('multi.emptySql')}
          </div>

          <div className="space-y-1.5 max-h-52 overflow-y-auto">
            <span className="text-xs font-medium text-slate-300">{t('multi.pickTargets')}</span>
            {connections.map((c) => (
              <label
                key={c.id}
                className="flex items-center justify-between p-2.5 bg-slate-900/60 border border-slate-700/60 rounded cursor-pointer hover:bg-slate-700/40 transition"
              >
                <div className="flex items-center space-x-2.5">
                  <input
                    type="checkbox"
                    checked={!!selected[c.id]}
                    onChange={() => toggleSelect(c.id)}
                    className="w-4 h-4 rounded text-purple-600 focus:ring-0 bg-slate-800 border-slate-600"
                  />
                  <span className="text-xs font-medium text-slate-200">{c.name}</span>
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

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-slate-850 border-t border-slate-700">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-slate-700 hover:bg-slate-600 rounded text-slate-300 transition"
          >
            {t('common.cancel')}
          </button>
          <button
            onClick={handleExecute}
            disabled={selectedCount === 0 || !currentSql.trim()}
            className="flex items-center space-x-1 px-4 py-1.5 text-xs bg-purple-600 hover:bg-purple-500 rounded text-white font-medium transition disabled:opacity-50"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span>{t('multi.run', { n: selectedCount })}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
