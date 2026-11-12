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
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-lg shadow-2xl overflow-hidden text-jb-text">
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border bg-jb-header">
          <div className="flex items-center space-x-2">
            <span className="w-2 h-2 rounded-full bg-jb-warn"></span>
            <h3 className="text-sm font-semibold text-jb-text">{t('variable.title')}</h3>
          </div>
          <button onClick={onClose} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3 max-h-[60vh] overflow-y-auto">
          <p className="text-xs text-jb-muted">
            {t('variable.desc')}
          </p>
          {variables.map((v) => (
            <div key={v} className="flex flex-col space-y-1">
              <label className="text-xs font-mono font-medium text-jb-warn">
                ${v} / :{v}
              </label>
              <input
                type="text"
                placeholder={t('variable.placeholder')}
                value={values[v] || ''}
                onChange={(e) => handleChange(v, e.target.value)}
                className="px-3 py-1.5 text-xs bg-jb-bg border border-jb-border rounded text-jb-text focus:outline-none focus:border-jb-accent font-mono"
              />
            </div>
          ))}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-jb-header border-t border-jb-border">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-jb-hover hover:bg-jb-border rounded text-jb-text transition"
          >
            {t('common.cancel')}
          </button>
          <button
            onClick={handleRun}
            className="flex items-center space-x-1 px-4 py-1.5 text-xs bg-jb-accent hover:brightness-110 rounded text-white font-medium transition"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span>{t('variable.run')}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
