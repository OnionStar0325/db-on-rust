import React, { useEffect, useRef } from 'react';
import { X, CheckCircle, AlertTriangle, Loader2 } from 'lucide-react';
import { useI18n } from '../i18n';

/** 적용 진행: 실행 중인 문장 순번(없으면 실행 중 아님), 성공한 문장 수, 실패한 문장 순번 */
export interface ApplyStep {
  current: number | null;
  done: number;
  failedAt: number | null;
}

interface ApplyModalProps {
  isOpen: boolean;
  onClose: () => void;
  sql: string | null;
  /** 적용할 문장 목록 (문장마다 왼쪽에 진행 표시) */
  statements?: string[];
  step?: ApplyStep | null;
  /** 문장 재사용 (UPDATE/INSERT/DELETE 를 바인드 변수 방식으로) */
  reuse?: boolean;
  onReuseChange?: (on: boolean) => void;
  error?: string | null;
  isProduction?: boolean;
  onConfirm: () => void;
  /** 미리보기 SQL 을 다시 만드는 중: 끝날 때까지 확정할 수 없다 */
  previewing?: boolean;
  /** DB 반영 진행 상태: 진행 중에는 닫기 대신 취소(롤백)만 할 수 있다 */
  applying?: 'idle' | 'running' | 'cancelling';
  /** 진행 중인 반영 취소 (커밋 전이면 트랜잭션 롤백) */
  onCancelApply?: () => void;
}

export const ApplyModal: React.FC<ApplyModalProps> = ({
  isOpen,
  onClose,
  sql,
  statements = [],
  step = null,
  reuse = false,
  onReuseChange,
  error,
  isProduction = false,
  onConfirm,
  previewing = false,
  applying = 'idle',
  onCancelApply,
}) => {
  const { t } = useI18n();
  const listRef = useRef<HTMLOListElement>(null);
  // 실행 중인 문장이 보이게 스크롤
  const current = step?.current ?? null;
  useEffect(() => {
    if (current == null) return;
    listRef.current?.querySelector(`[data-stmt="${current}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [current]);
  // 열리면 포커스를 창으로 옮기고(뒤쪽 그리드에 키가 들어가지 않게), 닫히면 원래 자리로 돌려준다
  const dialogRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!isOpen) return;
    const before = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    return () => before?.focus({ preventScroll: true });
  }, [isOpen]);
  if (!isOpen) return null;
  const busy = applying !== 'idle';
  // 문장 목록이 미리보기 SQL 과 같을 때만 문장별로 보여 준다 (아니면 SQL 전체)
  const list = sql && statements.length > 0 && statements.join('\n') === sql ? statements : null;
  // 문장 왼쪽 진행 표시 (에디터의 실행 표시와 같은 모양): 실행 중 회전, 완료 녹색, 실패 붉은 원
  const markOf = (i: number): 'running' | 'done' | 'failed' | null => {
    if (!step) return null;
    if (step.failedAt === i) return 'failed';
    if (step.current === i && busy) return 'running';
    return i < step.done ? 'done' : null;
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t('apply.title')}
        tabIndex={-1}
        className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-2xl shadow-2xl overflow-hidden text-jb-text outline-none"
      >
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

          {error && (
            <div className="p-3 bg-jb-error/10 border border-jb-error/60 rounded text-xs text-jb-text font-mono whitespace-pre-wrap break-words">
              {error}
            </div>
          )}
          {list ? (
            <ol ref={listRef} className="py-1 bg-jb-bg border border-jb-border rounded font-mono text-xs text-jb-text overflow-auto select-text max-h-60">
              {list.map((s, i) => {
                const mark = markOf(i);
                return (
                  <li key={i} data-stmt={i} className="flex items-start pr-3">
                    <span
                      aria-label={mark ? t(`apply.step.${mark}`) : undefined}
                      className={`relative shrink-0 w-6 h-[18px] ${mark === 'running' ? 'sql-run-mark-running' : mark === 'done' ? 'sql-run-mark-done' : ''}`}
                    >
                      {mark === 'failed' && <span className="absolute left-1/2 top-1/2 -ml-[4.5px] -mt-[4.5px] w-[9px] h-[9px] rounded-full bg-jb-error" />}
                    </span>
                    <pre className="whitespace-pre leading-[18px]">{s}</pre>
                  </li>
                );
              })}
            </ol>
          ) : (
            !error && (
              <div className="p-3 bg-jb-bg border border-jb-border rounded font-mono text-xs text-jb-text overflow-x-auto select-text max-h-48">
                <pre>{sql || t('apply.empty')}</pre>
              </div>
            )
          )}

          {onReuseChange && (
            <label className={`flex items-start space-x-2 text-xs ${busy ? 'opacity-50' : 'cursor-pointer'}`}>
              <input type="checkbox" className="mt-0.5" checked={reuse} disabled={busy} onChange={(e) => onReuseChange(e.target.checked)} />
              <span>
                <span className="block font-semibold">{t('apply.reuse')}</span>
                <span className="block text-[11px] text-jb-muted leading-relaxed">{t('apply.reuseDesc')}</span>
              </span>
            </label>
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
            disabled={!sql || !!error || busy || previewing}
            className={`flex items-center space-x-1.5 px-4 py-1.5 text-xs rounded text-jb-bg font-bold transition hover:brightness-110 ${
              isProduction ? 'bg-jb-error' : 'bg-jb-success'
            } disabled:opacity-50 disabled:cursor-not-allowed`}
          >
            <span>{isProduction ? t('apply.confirmProd') : t('apply.confirm')}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
