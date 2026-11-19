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

/** 브라우저 기본 confirm() 대신 쓰는 확인 창 */
export interface ConfirmOptions {
  /** 굵은 제목. 없으면 기본 제목(확인) */
  title?: string;
  message: string;
  detail?: string;
  /** 대상 환경 (이름과 환경 색): 운영 등 어느 접속에 실행하는지 눈에 띄게 보여 준다 */
  envs?: { label: string; color: string }[];
  /** 되돌리기 어려운 동작: 확인 버튼을 위험 색으로, 처음 포커스는 취소 버튼에 둔다 */
  danger?: boolean;
  /** 확인 버튼 글자 (없으면 '확인') */
  confirmLabel?: string;
}

interface Api {
  show: (o: MessageOptions) => void;
  error: (title: string, detail?: string) => void;
  warning: (message: string) => void;
  info: (message: string) => void;
  success: (message: string) => void;
  /** 확인 창. 확인을 누르면 true, 취소·닫기·Esc 는 false */
  confirm: (o: ConfirmOptions) => Promise<boolean>;
}

type QueueItem = (MessageOptions & { id: number; confirm?: undefined }) | (ConfirmOptions & { id: number; confirm: (ok: boolean) => void });

const Ctx = createContext<Api | null>(null);

const STYLE: Record<MessageKind, { Icon: React.ComponentType<{ className?: string }>; color: string; bar: string; button: string }> = {
  error: { Icon: XCircle, color: 'text-jb-error', bar: 'bg-jb-error', button: 'bg-jb-accent hover:bg-jb-accent/85' },
  warning: { Icon: AlertTriangle, color: 'text-jb-warn', bar: 'bg-jb-warn', button: 'bg-jb-accent hover:bg-jb-accent/85' },
  info: { Icon: Info, color: 'text-jb-accent', bar: 'bg-jb-accent', button: 'bg-jb-accent hover:bg-jb-accent/85' },
  success: { Icon: CheckCircle2, color: 'text-jb-success', bar: 'bg-jb-success', button: 'bg-jb-accent hover:bg-jb-accent/85' },
};

export const MessageProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  // 여러 메시지가 겹치면 차례로 보여 준다
  const [queue, setQueue] = useState<QueueItem[]>([]);
  const seq = useRef(0);

  const show = useCallback((o: MessageOptions) => setQueue((q) => [...q, { ...o, id: ++seq.current }]), []);
  const confirm = useCallback(
    (o: ConfirmOptions) => new Promise<boolean>((resolve) => setQueue((q) => [...q, { ...o, id: ++seq.current, confirm: resolve }])),
    [],
  );
  const api = useMemo<Api>(
    () => ({
      show,
      error: (title, detail) => show({ kind: 'error', title, detail }),
      warning: (message) => show({ kind: 'warning', message }),
      info: (message) => show({ kind: 'info', message }),
      success: (message) => show({ kind: 'success', message }),
      confirm,
    }),
    [show, confirm],
  );

  // 맨 앞 항목을 닫는다. 확인 창이면 결과를 알린다
  const close = useCallback((ok = false) => {
    setQueue((q) => {
      q[0]?.confirm?.(ok);
      return q.slice(1);
    });
  }, []);
  const head = queue[0];

  return (
    <Ctx.Provider value={api}>
      {children}
      {head &&
        (head.confirm ? (
          <ConfirmDialog key={head.id} opts={head} onClose={close} />
        ) : (
          <MessageDialog key={head.id} msg={head} remaining={queue.length - 1} onClose={() => close()} />
        ))}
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

/** 확인 창: 대상 환경 표시, 취소/확인. Esc·바깥 클릭·X 는 취소 */
const ConfirmDialog: React.FC<{ opts: ConfirmOptions; onClose: (ok?: boolean) => void }> = ({ opts, onClose }) => {
  const { t } = useI18n();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const okRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    // 위험한 동작은 취소에, 아니면 확인에 처음 포커스 (Enter 로 바로 누르지 않도록)
    (opts.danger ? cancelRef : okRef).current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose(false);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [onClose, opts.danger]);

  return (
    <div
      className="fixed inset-0 z-[100] flex items-center justify-center bg-black/60 backdrop-blur-[2px] p-4"
      onMouseDown={(e) => e.target === e.currentTarget && onClose(false)}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-dialog-title"
        aria-describedby="confirm-dialog-message"
        className="relative w-full max-w-lg bg-jb-panel border border-jb-border rounded-lg shadow-2xl overflow-hidden text-xs text-jb-text animate-[msgIn_120ms_ease-out]"
      >
        <div className={`h-0.5 ${opts.danger ? 'bg-jb-error' : 'bg-jb-warn'}`} />
        <div className="flex items-start px-4 pt-4 pb-3 space-x-3">
          <AlertTriangle className={`w-5 h-5 mt-0.5 shrink-0 ${opts.danger ? 'text-jb-error' : 'text-jb-warn'}`} />
          <div className="flex-1 min-w-0">
            <h3 id="confirm-dialog-title" className="text-sm font-semibold leading-snug break-words">
              {opts.title ?? t('dialog.confirm')}
            </h3>
            {opts.envs && opts.envs.length > 0 && (
              // 대상 환경: 색 점 + 이름 (환경 색은 접속 대상 표시에만 쓴다)
              <div className="mt-1.5 flex flex-wrap gap-1.5" aria-label={t('dialog.targetEnv')}>
                {opts.envs.map((e) => (
                  <span key={e.label} className="flex items-center space-x-1 px-1.5 py-0.5 rounded border border-jb-border bg-jb-bg font-mono text-[11px]">
                    <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: e.color }} />
                    <span style={{ color: e.color }} className="font-semibold">{e.label}</span>
                  </span>
                ))}
              </div>
            )}
            <p id="confirm-dialog-message" className="mt-1.5 text-jb-text/90 leading-relaxed whitespace-pre-wrap break-words">{opts.message}</p>
          </div>
          <button onClick={() => onClose(false)} title={t('common.close')} className="p-1 -mt-1 -mr-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        {opts.detail && (
          <div className="px-4 pb-3">
            <pre className="max-h-64 overflow-auto rounded border border-jb-border bg-jb-bg px-3 py-2 font-mono text-[11px] leading-relaxed text-jb-text/90 whitespace-pre-wrap break-words select-text">
              {opts.detail}
            </pre>
          </div>
        )}

        <div className="flex items-center justify-end space-x-2 px-4 py-2.5 border-t border-jb-border bg-jb-header">
          <button
            ref={cancelRef}
            onClick={() => onClose(false)}
            className="min-w-[72px] px-3 py-1 rounded border border-jb-border text-jb-text hover:bg-jb-hover focus:outline-none focus:ring-2 focus:ring-jb-accent/60"
          >
            {t('common.cancel')}
          </button>
          <button
            ref={okRef}
            onClick={() => onClose(true)}
            className={`min-w-[72px] px-3 py-1 rounded font-semibold focus:outline-none focus:ring-2 focus:ring-jb-accent/60 ${
              opts.danger ? 'bg-jb-error text-jb-bg hover:brightness-110' : 'bg-jb-accent text-white hover:bg-jb-accent/85'
            }`}
          >
            {opts.confirmLabel ?? t('common.ok')}
          </button>
        </div>
      </div>
    </div>
  );
};
