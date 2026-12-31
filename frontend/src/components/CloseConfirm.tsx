import React, { useEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import { AlertTriangle } from 'lucide-react';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n';
import { useDialogKeys } from '../app/closeGuard';
import { RunningItem, Unfinished, UnfinishedItem, nothingUnfinished } from '../app/unfinished';
import { hasSaveProblem } from '../utils/clientState';

/** 종류마다 보여 줄 항목 수. 넘으면 "외 N개" 로 줄인다 */
const MAX_ITEMS = 5;

const KIND_LABEL: Record<RunningItem['kind'], MessageKey> = {
  run: 'close.kindRun',
  apply: 'close.kindApply',
  commit: 'close.kindCommit',
  export: 'close.kindExport',
  import: 'close.kindImport',
};

/** 데스크톱 앱을 닫기 전 확인 창. 다른 대화상자 위에 뜬다. Esc·바깥 클릭은 닫지 않기 */
export const CloseConfirm: React.FC<{ work: Unfinished; onStay: () => void; onLeave: () => void }> = ({ work, onStay, onLeave }) => {
  const { t } = useI18n();
  const stayRef = useRef<HTMLButtonElement>(null);
  const leaveRef = useRef<HTMLButtonElement>(null);
  useDialogKeys(() => [stayRef.current, leaveRef.current], onStay);

  useEffect(() => {
    const before = document.activeElement;
    stayRef.current?.focus();
    return () => {
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    };
  }, []);

  const section = (title: string, items: (UnfinishedItem & { kind?: RunningItem['kind'] })[], note?: string) =>
    items.length > 0 && (
      <section className="mt-3">
        <h4 className="font-semibold">{title}</h4>
        <ul className="mt-1 rounded border border-jb-border bg-jb-bg divide-y divide-jb-border">
          {items.slice(0, MAX_ITEMS).map((x, i) => (
            <li key={i} className="px-2 py-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 min-w-0">
              <span className="min-w-0 font-mono text-[11px] [overflow-wrap:anywhere]">{x.name}</span>
              {x.kind && <span className="text-[11px] text-jb-muted">{t(KIND_LABEL[x.kind])}</span>}
              {x.envs.slice(0, MAX_ITEMS).map((e) => (
                <span key={e.label} className="flex items-center space-x-1 text-[11px] text-jb-muted min-w-0">
                  <span className="w-2 h-2 rounded-full shrink-0" style={{ backgroundColor: e.color }} />
                  <span className="min-w-0 break-words">{e.label}</span>
                </span>
              ))}
              {x.envs.length > MAX_ITEMS && <span className="text-[11px] text-jb-muted">{t('close.more', { n: x.envs.length - MAX_ITEMS })}</span>}
            </li>
          ))}
          {items.length > MAX_ITEMS && <li className="px-2 py-1 text-[11px] text-jb-muted">{t('close.more', { n: items.length - MAX_ITEMS })}</li>}
        </ul>
        {note && <p className="mt-1 text-[11px] text-jb-muted">{note}</p>}
      </section>
    );

  // 창을 띄운 뒤에 작업이 모두 끝났으면 잃는 것이 없다
  const done = nothingUnfinished(work);
  const reachesDb = work.running.some((x) => x.kind === 'run' || x.kind === 'apply' || x.kind === 'commit');

  return createPortal(
    <div
      className="fixed inset-0 z-[1100] flex items-center justify-center bg-black/60 backdrop-blur-[2px] p-4 select-none font-sans"
      onMouseDown={(e) => e.target === e.currentTarget && onStay()}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="close-confirm-title"
        aria-describedby="close-confirm-body"
        className="w-full max-w-lg max-h-full flex flex-col bg-jb-panel border border-jb-border rounded-lg shadow-2xl overflow-hidden text-xs text-jb-text animate-[msgIn_120ms_ease-out]"
      >
        <div className={`h-0.5 shrink-0 ${done ? 'bg-jb-accent' : 'bg-jb-error'}`} />
        <div className="flex items-start px-4 pt-4 pb-3 space-x-3 min-h-0 overflow-y-auto">
          <AlertTriangle className={`w-5 h-5 mt-0.5 shrink-0 ${done ? 'text-jb-muted' : 'text-jb-error'}`} />
          <div className="flex-1 min-w-0">
            <h3 id="close-confirm-title" className="text-sm font-semibold leading-snug">
              {t('close.title')}
            </h3>
            <div id="close-confirm-body">
              {done && <p className="mt-1.5">{t('close.nothingLeft')}</p>}
              {section(t('close.unapplied'), work.unapplied)}
              {section(t('close.uncommitted'), work.uncommitted)}
              {section(t('close.running'), work.running, reachesDb ? t('close.runningNote') : undefined)}
              {!hasSaveProblem() && <p className="mt-3 text-jb-muted">{t('close.editorSaved')}</p>}
            </div>
          </div>
        </div>
        <div className="shrink-0 flex flex-wrap items-center justify-end gap-2 px-4 py-2.5 border-t border-jb-border bg-jb-header">
          <button
            ref={stayRef}
            onClick={onStay}
            className="min-w-[72px] px-3 py-1 rounded font-semibold bg-jb-accent text-white hover:bg-jb-accent/85 focus:outline-none focus:ring-2 focus:ring-jb-accent/60"
          >
            {t('close.stay')}
          </button>
          <button
            ref={leaveRef}
            onClick={onLeave}
            className="min-w-[72px] px-3 py-1 rounded border border-jb-border text-jb-text hover:bg-jb-hover focus:outline-none focus:ring-2 focus:ring-jb-accent/60"
          >
            {done ? t('common.close') : t('close.leave')}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
};
