import React, { useState } from 'react';
import { X, Play } from 'lucide-react';
import { useI18n } from '../i18n';

interface VariableModalProps {
  isOpen: boolean;
  onClose: () => void;
  variables: string[];
  onConfirm: (values: Record<string, string>) => void;
}

export const VariableModal: React.FC<VariableModalProps> = ({ isOpen, onClose, variables, onConfirm }) => {
  const { t } = useI18n();
  const [values, setValues] = useState<Record<string, string>>({});

  if (!isOpen || variables.length === 0) return null;

  const handleChange = (varName: string, val: string) => {
    setValues((prev) => ({ ...prev, [varName]: val }));
  };

  const handleRun = () => {
    onConfirm(values);
    onClose();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="bg-slate-800 border border-slate-700 rounded-lg w-full max-w-lg shadow-2xl overflow-hidden">
        <div className="flex items-center justify-between px-4 py-3 border-b border-slate-700 bg-slate-850">
          <div className="flex items-center space-x-2">
            <span className="w-2 h-2 rounded-full bg-amber-400"></span>
            <h3 className="text-sm font-semibold text-slate-100">{t('variable.title')}</h3>
          </div>
          <button onClick={onClose} className="p-1 text-slate-400 hover:text-white rounded hover:bg-slate-700">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3 max-h-[60vh] overflow-y-auto">
          <p className="text-xs text-slate-400">
            {t('variable.desc')}
          </p>
          {variables.map((v) => (
            <div key={v} className="flex flex-col space-y-1">
              <label className="text-xs font-mono font-medium text-amber-300">
                ${v} / :{v}
              </label>
              <input
                type="text"
                placeholder={t('variable.placeholder')}
                value={values[v] || ''}
                onChange={(e) => handleChange(v, e.target.value)}
                className="px-3 py-1.5 text-xs bg-slate-900 border border-slate-700 rounded text-slate-100 focus:outline-none focus:border-blue-500 font-mono"
              />
            </div>
          ))}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-slate-850 border-t border-slate-700">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-slate-700 hover:bg-slate-600 rounded text-slate-300 transition"
          >
            {t('common.cancel')}
          </button>
          <button
            onClick={handleRun}
            className="flex items-center space-x-1 px-4 py-1.5 text-xs bg-blue-600 hover:bg-blue-500 rounded text-white font-medium transition"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span>{t('variable.run')}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
