import React from 'react';
import { X, CheckCircle, AlertTriangle } from 'lucide-react';
import { useI18n } from '../i18n';

interface ApplyModalProps {
  isOpen: boolean;
  onClose: () => void;
  sql: string | null;
  error?: string | null;
  isProduction?: boolean;
  onConfirm: () => void;
}

export const ApplyModal: React.FC<ApplyModalProps> = ({
  isOpen,
  onClose,
  sql,
  error,
  isProduction = false,
  onConfirm,
}) => {
  const { t } = useI18n();
  if (!isOpen) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4">
      <div className="bg-slate-800 border border-slate-700 rounded-lg w-full max-w-2xl shadow-2xl overflow-hidden">
        <div className="flex items-center justify-between px-4 py-3 border-b border-slate-700 bg-slate-850">
          <div className="flex items-center space-x-2">
            <CheckCircle className="w-4 h-4 text-emerald-400" />
            <h3 className="text-sm font-semibold text-slate-100">{t('apply.title')}</h3>
          </div>
          <button onClick={onClose} className="p-1 text-slate-400 hover:text-white rounded hover:bg-slate-700">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3">
          {isProduction && (
            <div className="flex items-start space-x-2 p-3 bg-red-950/60 border border-red-700/60 rounded text-red-200 text-xs">
              <AlertTriangle className="w-4 h-4 text-red-400 shrink-0 mt-0.5" />
              <div>
                <strong className="font-bold text-red-300">{t('apply.prodTitle')}</strong>
                <p>{t('apply.prodBody')}</p>
              </div>
            </div>
          )}

          <p className="text-xs text-slate-400">
            {t('apply.desc')}
          </p>

          {error ? (
            <div className="p-3 bg-red-900/40 border border-red-700 rounded text-xs text-red-300 font-mono">
              {error}
            </div>
          ) : (
            <div className="p-3 bg-slate-900 border border-slate-700 rounded font-mono text-xs text-blue-300 overflow-x-auto select-text max-h-48">
              <pre>{sql || t('apply.empty')}</pre>
            </div>
          )}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-slate-850 border-t border-slate-700">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-slate-700 hover:bg-slate-600 rounded text-slate-300 transition"
          >
            {t('common.cancel')}
          </button>
          <button
            onClick={onConfirm}
            disabled={!sql || !!error}
            className={`px-4 py-1.5 text-xs rounded text-white font-medium transition ${
              isProduction ? 'bg-red-600 hover:bg-red-500' : 'bg-emerald-600 hover:bg-emerald-500'
            } disabled:opacity-50 disabled:cursor-not-allowed`}
          >
            {isProduction ? t('apply.confirmProd') : t('apply.confirm')}
          </button>
        </div>
      </div>
    </div>
  );
};
