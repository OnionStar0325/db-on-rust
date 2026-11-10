import React from 'react';
import { X, CheckCircle, AlertTriangle } from 'lucide-react';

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
  if (!isOpen) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4">
      <div className="bg-slate-800 border border-slate-700 rounded-lg w-full max-w-2xl shadow-2xl overflow-hidden">
        <div className="flex items-center justify-between px-4 py-3 border-b border-slate-700 bg-slate-850">
          <div className="flex items-center space-x-2">
            <CheckCircle className="w-4 h-4 text-emerald-400" />
            <h3 className="text-sm font-semibold text-slate-100">그리드 변경 사항 적용 (Apply SQL)</h3>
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
                <strong className="font-bold text-red-300">운영 환경(Production) 경고:</strong>
                <p>실제 운영 데이터베이스에 변경 사항이 즉시 적용됩니다. 생성된 SQL을 꼼꼼히 확인하세요.</p>
              </div>
            </div>
          )}

          <p className="text-xs text-slate-400">
            그리드에서 편집된 셀을 바탕으로 역생성된 SQL 문입니다. 확인 후 적용 버튼을 누르면 데이터베이스에 반영됩니다.
          </p>

          {error ? (
            <div className="p-3 bg-red-900/40 border border-red-700 rounded text-xs text-red-300 font-mono">
              {error}
            </div>
          ) : (
            <div className="p-3 bg-slate-900 border border-slate-700 rounded font-mono text-xs text-blue-300 overflow-x-auto select-text max-h-48">
              <pre>{sql || '생성된 SQL이 없습니다.'}</pre>
            </div>
          )}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-slate-850 border-t border-slate-700">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-xs bg-slate-700 hover:bg-slate-600 rounded text-slate-300 transition"
          >
            취소
          </button>
          <button
            onClick={onConfirm}
            disabled={!sql || !!error}
            className={`px-4 py-1.5 text-xs rounded text-white font-medium transition ${
              isProduction ? 'bg-red-600 hover:bg-red-500' : 'bg-emerald-600 hover:bg-emerald-500'
            } disabled:opacity-50 disabled:cursor-not-allowed`}
          >
            {isProduction ? '위험 확인 및 적용' : '데이터베이스에 적용'}
          </button>
        </div>
      </div>
    </div>
  );
};
