import React from 'react';
import { X, CheckCircle, AlertTriangle, Loader2 } from 'lucide-react';
import { useI18n } from '../i18n';

interface ApplyModalProps {
  isOpen: boolean;
  onClose: () => void;
  sql: string | null;
  error?: string | null;
  isProduction?: boolean;
  onConfirm: () => void;
  /** DB 반영 진행 상태: 진행 중에는 닫기 대신 취소(롤백)만 할 수 있다 */
  applying?: 'idle' | 'running' | 'cancelling';
  /** 진행 중인 반영 취소 (커밋 전이면 트랜잭션 롤백) */
  onCancelApply?: () => void;
}

export const ApplyModal: React.FC<ApplyModalProps> = ({
  isOpen,
  onClose,
  sql,
  error,
  isProduction = false,
  onConfirm,
  applying = 'idle',
  onCancelApply,
}) => {
  const { t } = useI18n();
  if (!isOpen) return null;
  const busy = applying !== 'idle';

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-2xl shadow-2xl overflow-hidden text-jb-text">
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border bg-jb-header">
          <div className="flex items-center space-x-2">
            <CheckCircle className="w-4 h-4 text-jb-success" />
            <h3 className="text-sm font-semibold text-jb-text">{t('apply.title')}</h3>
          </div>
          <button
            onClick={onClose}
            disabled={busy}
            title={busy ? t('apply.busyClose') : undefined}
            className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3">
          {isProduction && (
            <div className="flex items-start space-x-2 p-3 bg-jb-error/10 border border-jb-error/60 rounded text-jb-text text-xs">
              <AlertTriangle className="w-4 h-4 text-jb-error shrink-0 mt-0.5" />
              <div>
                <strong className="font-bold text-jb-text">{t('apply.prodTitle')}</strong>
                <p>{t('apply.prodBody')}</p>
              </div>
            </div>
          )}

          <p className="text-xs text-jb-muted">
            {t('apply.desc')}
          </p>

          {error ? (
            <div className="p-3 bg-jb-error/10 border border-jb-error/60 rounded text-xs text-jb-text font-mono">
              {error}
            </div>
          ) : (
            <div className="p-3 bg-jb-bg border border-jb-border rounded font-mono text-xs text-jb-text overflow-x-auto select-text max-h-48">
              <pre>{sql || t('apply.empty')}</pre>
            </div>
          )}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 bg-jb-header border-t border-jb-border">
          {/* 진행 표시: 반영 중 / 취소(롤백) 중 */}
          {busy && (
            <span role="status" className="mr-auto flex items-center space-x-1.5 text-xs text-jb-muted">
              <Loader2 className="w-3.5 h-3.5 animate-spin text-jb-accent" />
              <span>{applying === 'cancelling' ? t('apply.cancelling') : t('apply.running')}</span>
            </span>
          )}
          {busy ? (
            <button
              onClick={onCancelApply}
              disabled={applying === 'cancelling' || !onCancelApply}
              title={t('apply.cancelHint')}
              className="px-3 py-1.5 text-xs bg-jb-hover hover:bg-jb-border rounded text-jb-text transition disabled:opacity-50 disabled:cursor-not-allowed"
            >
              {t('apply.cancelRun')}
            </button>
          ) : (
            <button
              onClick={onClose}
              className="px-3 py-1.5 text-xs bg-jb-hover hover:bg-jb-border rounded text-jb-text transition"
            >
              {t('common.cancel')}
            </button>
          )}
          <button
            onClick={onConfirm}
            disabled={!sql || !!error || busy}
            className={`flex items-center space-x-1.5 px-4 py-1.5 text-xs rounded text-jb-bg font-bold transition hover:brightness-110 ${
              isProduction ? 'bg-jb-error' : 'bg-jb-success'
            } disabled:opacity-50 disabled:cursor-not-allowed`}
          >
            {busy && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
            <span>{isProduction ? t('apply.confirmProd') : t('apply.confirm')}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
