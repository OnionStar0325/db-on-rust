import React, { useState } from 'react';
import { X, Copy, Check } from 'lucide-react';
import { useI18n } from '../i18n';

interface JsonModalProps {
  isOpen: boolean;
  onClose: () => void;
  data: any;
  title?: string;
}

export const JsonModal: React.FC<JsonModalProps> = ({ isOpen, onClose, data, title = 'JSON Viewer' }) => {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);

  if (!isOpen) return null;

  const jsonString = typeof data === 'string' 
    ? (() => { try { return JSON.stringify(JSON.parse(data), null, 2); } catch { return data; } })()
    : JSON.stringify(data, null, 2);

  const handleCopy = () => {
    navigator.clipboard.writeText(jsonString);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="bg-slate-800 border border-slate-700 rounded-lg w-full max-w-3xl max-h-[80vh] flex flex-col shadow-2xl">
        <div className="flex items-center justify-between px-4 py-3 border-b border-slate-700 bg-slate-850">
          <div className="flex items-center space-x-2">
            <span className="text-sm font-semibold text-blue-400">{t('json.title')}</span>
            <span className="text-xs text-slate-400">({title})</span>
          </div>
          <div className="flex items-center space-x-2">
            <button
              onClick={handleCopy}
              className="flex items-center space-x-1 px-2.5 py-1 text-xs bg-slate-700 hover:bg-slate-600 rounded text-slate-200 transition"
            >
              {copied ? <Check className="w-3.5 h-3.5 text-green-400" /> : <Copy className="w-3.5 h-3.5" />}
              <span>{copied ? t('common.copied') : t('common.copy')}</span>
            </button>
            <button
              onClick={onClose}
              className="p-1 text-slate-400 hover:text-white rounded hover:bg-slate-700"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>
        <div className="p-4 overflow-auto font-mono text-xs text-emerald-400 bg-slate-900 rounded-b-lg select-text leading-relaxed">
          <pre>{jsonString}</pre>
        </div>
      </div>
    </div>
  );
};
