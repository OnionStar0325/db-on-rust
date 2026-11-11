import React, { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, Check, CheckCircle2, Copy, Info, X, XCircle } from 'lucide-react';
import { useI18n } from '../i18n';

/** 브라우저 기본 alert() 대신 쓰는 메시지 팝업 */
export type MessageKind = 'error' | 'warning' | 'info' | 'success';

export interface MessageOptions {
  kind?: MessageKind;
  /** 굵은 제목. 없으면 종류별 기본 제목 */
  title?: string;
  /** 본문 한두 줄 */
  message?: string;
  /** 오류 원문 등 긴 내용: 고정폭 상자에 표시하고 복사할 수 있다 */
  detail?: string;
}

interface Api {
  show: (o: MessageOptions) => void;
  error: (title: string, detail?: string) => void;
  warning: (message: string) => void;
  info: (message: string) => void;
  success: (message: string) => void;
}

const Ctx = createContext<Api | null>(null);

const STYLE: Record<MessageKind, { Icon: React.ComponentType<{ className?: string }>; color: string; bar: string; button: string }> = {
  error: { Icon: XCircle, color: 'text-jb-error', bar: 'bg-jb-error', button: 'bg-jb-accent hover:bg-jb-accent/85' },
  warning: { Icon: AlertTriangle, color: 'text-jb-warn', bar: 'bg-jb-warn', button: 'bg-jb-accent hover:bg-jb-accent/85' },
  info: { Icon: Info, color: 'text-jb-accent', bar: 'bg-jb-accent', button: 'bg-jb-accent hover:bg-jb-accent/85' },
  success: { Icon: CheckCircle2, color: 'text-jb-success', bar: 'bg-jb-success', button: 'bg-jb-accent hover:bg-jb-accent/85' },
};

export const MessageProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  // 여러 메시지가 겹치면 차례로 보여 준다
  const [queue, setQueue] = useState<(MessageOptions & { id: number })[]>([]);
  const seq = useRef(0);

  const show = useCallback((o: MessageOptions) => setQueue((q) => [...q, { ...o, id: ++seq.current }]), []);
  const api = useMemo<Api>(
    () => ({
      show,
      error: (title, detail) => show({ kind: 'error', title, detail }),
      warning: (message) => show({ kind: 'warning', message }),
      info: (message) => show({ kind: 'info', message }),
      success: (message) => show({ kind: 'success', message }),
    }),
    [show],
  );

  const close = useCallback(() => setQueue((q) => q.slice(1)), []);

  return (
    <Ctx.Provider value={api}>
      {children}
      {queue.length > 0 && <MessageDialog key={queue[0].id} msg={queue[0]} remaining={queue.length - 1} onClose={close} />}
    </Ctx.Provider>
  );
};

export const useMessage = (): Api => {
  const ctx = useContext(Ctx);
  if (!ctx) throw new Error('useMessage must be used within MessageProvider');
  return ctx;
};

const MessageDialog: React.FC<{ msg: MessageOptions; remaining: number; onClose: () => void }> = ({ msg, remaining, onClose }) => {
  const { t } = useI18n();
  const kind = msg.kind ?? 'info';
  const { Icon, color, bar, button } = STYLE[kind];
  const title = msg.title ?? t(`dialog.${kind}`);
  const okRef = useRef<HTMLButtonElement>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    okRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    // 캡처 단계: 뒤에 열린 모달이나 에디터 단축키보다 먼저 처리
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [onClose]);

  const copy = () => {
    const text = [msg.title, msg.message, msg.detail].filter(Boolean).join('\n\n');
    navigator.clipboard?.writeText(text).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <div
      className="fixed inset-0 z-[100] flex items-center justify-center bg-black/60 backdrop-blur-[2px] p-4"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="msg-dialog-title"
        className="relative w-full max-w-lg bg-jb-panel border border-jb-border rounded-lg shadow-2xl overflow-hidden text-xs text-jb-text animate-[msgIn_120ms_ease-out]"
      >
        <div className={`h-0.5 ${bar}`} />
        <div className="flex items-start px-4 pt-4 pb-3 space-x-3">
          <Icon className={`w-5 h-5 mt-0.5 shrink-0 ${color}`} />
          <div className="flex-1 min-w-0">
            <h3 id="msg-dialog-title" className="text-sm font-semibold leading-snug break-words">
              {title}
            </h3>
            {msg.message && <p className="mt-1.5 text-jb-text/90 leading-relaxed whitespace-pre-wrap break-words">{msg.message}</p>}
          </div>
          <button onClick={onClose} title={t('common.close')} className="p-1 -mt-1 -mr-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        {msg.detail && (
          <div className="px-4 pb-3">
            <pre className="max-h-64 overflow-auto rounded border border-jb-border bg-jb-bg px-3 py-2 font-mono text-[11px] leading-relaxed text-jb-text/90 whitespace-pre-wrap break-words select-text">
              {msg.detail}
            </pre>
          </div>
        )}

        <div className="flex items-center justify-between px-4 py-2.5 border-t border-jb-border bg-jb-header">
          <div className="text-[11px] text-jb-muted">{remaining > 0 ? t('dialog.more', { n: remaining }) : ''}</div>
          <div className="flex items-center space-x-2">
            {(msg.detail || kind === 'error') && (
              <button
                onClick={copy}
                className="flex items-center space-x-1 px-2.5 py-1 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover"
              >
                {copied ? <Check className="w-3.5 h-3.5 text-jb-success" /> : <Copy className="w-3.5 h-3.5" />}
                <span>{copied ? t('common.copied') : t('common.copy')}</span>
              </button>
            )}
            <button
              ref={okRef}
              onClick={onClose}
              className={`min-w-[72px] px-3 py-1 rounded text-white font-semibold focus:outline-none focus:ring-2 focus:ring-jb-accent/60 ${button}`}
            >
              {t('common.ok')}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
