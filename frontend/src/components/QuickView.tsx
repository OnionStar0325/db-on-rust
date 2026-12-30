import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { GripHorizontal, Loader2 } from 'lucide-react';
import { useI18n } from '../i18n';
import { SQL_LANGUAGE_ID } from './sqlLanguage';

export interface QuickIndex {
  name: string;
  unique: boolean;
  /** 인덱스 안의 순서대로 (내림차순은 ` DESC`, 식 인덱스는 식) */
  columns: string[];
}

/** Ctrl+Q 정의 보기(Quick View)에 보여 줄 내용 */
export interface QuickViewContent {
  /** 위쪽 한 줄 설명 (별칭이 가리키는 대상 등). 간단한 마크다운: **굵게**, `코드` */
  lead?: string;
  /** 정의를 보여 줄 수 없을 때의 알림 (간단한 마크다운) */
  message?: string;
  /** 오브젝트 종류·이름 */
  title?: { kind: string; name: string; synonym?: string };
  /** 정의 (SQL) */
  code?: string;
  /** 테이블/뷰: 테이블 코멘트 */
  comment?: string | null;
  /** 테이블/뷰: 코멘트가 있는 컬럼의 코멘트 (컬럼 순서대로) */
  columnComments?: { column: string; comment: string }[] | null;
  /** 테이블/뷰: 인덱스 (읽지 못했으면 null) */
  indexes?: QuickIndex[] | null;
  /** 정의 SQL 의 에디터 언어 (접속한 DBMS) */
  language?: string;
  /** 코멘트·인덱스를 스키마 캐시에서 가져왔으면 그 정보를 읽은 시각 (epoch ms) */
  cachedAt?: number | null;
  /** 코멘트·인덱스를 읽지 못한 까닭 */
  detailsError?: string | null;
  /** 코멘트·인덱스를 DB 에서 읽는 중 (정의는 먼저 보여 준다) */
  detailsLoading?: boolean;
  /** 캐시에 없던 코멘트·인덱스를 읽는다 (Editor 가 부르고 결과를 합친다) */
  loadDetails?: () => Promise<Partial<QuickViewContent>>;
}

/** **굵게** 와 `코드` 만 해석한다 (번역 문구의 강조용) */
const inlineMarkdown = (text: string): React.ReactNode[] =>
  text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part, i) => {
    if (part.startsWith('**') && part.endsWith('**') && part.length > 4) return <b key={i}>{part.slice(2, -2)}</b>;
    if (part.startsWith('`') && part.endsWith('`') && part.length > 2) {
      return (
        <code key={i} className="font-mono text-jb-text">
          {part.slice(1, -1)}
        </code>
      );
    }
    return <React.Fragment key={i}>{part}</React.Fragment>;
  });

/** SQL 을 에디터와 같은 색으로 (Monaco colorize). 색을 입히기 전에는 그냥 글자 */
const ColorizedSql: React.FC<{ monaco: any; code: string; language: string }> = ({ monaco, code, language }) => {
  const [html, setHtml] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setHtml(null);
    Promise.resolve(monaco?.editor?.colorize?.(code, language, { tabSize: 2 }))
      .then((h: unknown) => {
        if (live && typeof h === 'string') setHtml(h);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [monaco, code, language]);
  const cls = 'm-0 px-3 py-2 bg-jb-bg font-mono text-[12px] leading-[18px] whitespace-pre text-jb-text';
  // colorize 는 원문을 이스케이프한 HTML 을 돌려준다
  return html !== null ? <pre className={cls} dangerouslySetInnerHTML={{ __html: html }} /> : <pre className={cls}>{code}</pre>;
};

const pad = (n: number) => String(n).padStart(2, '0');
const formatTime = (ms: number) => {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
};

/** 창 안의 내용 */
const QuickViewBody: React.FC<{ monaco: any; loading: boolean; content: QuickViewContent | null }> = ({ monaco, loading, content }) => {
  const { t } = useI18n();
  const c = content ?? {};
  const isTable = c.title && (c.title.kind === 'TABLE' || c.title.kind === 'VIEW');
  if (loading) {
    return (
      <div role="status" className="flex items-center gap-2 px-3 py-2 text-[11px] text-jb-muted">
        <Loader2 className="w-3.5 h-3.5 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        {t('quickView.loading')}
      </div>
    );
  }
  return (
    <>
      {c.lead && <div className="px-3 pt-2 pb-1">{inlineMarkdown(c.lead)}</div>}
      {c.message && <div className="px-3 py-2 whitespace-pre-wrap">{inlineMarkdown(c.message)}</div>}
      {c.title && (
        <div className="px-3 pt-2 pb-1">
          <b>{c.title.kind}</b> <code className="font-mono">{c.title.name}</code>
          {c.title.synonym && (
            <span className="text-jb-muted">
              {' '}← SYNONYM <code className="font-mono">{c.title.synonym}</code>
            </span>
          )}
        </div>
      )}
      {isTable && c.comment && (
        <div className="px-3 pb-1 text-jb-muted whitespace-pre-wrap break-words">
          <span className="sr-only">{t('quickView.comment')}: </span>
          {c.comment}
        </div>
      )}
      {c.code && <ColorizedSql monaco={monaco} code={c.code} language={c.language ?? SQL_LANGUAGE_ID} />}
      {isTable && c.indexes && c.indexes.length > 0 && (
        <div className="px-3 pb-2">
          <div className="pt-1 pb-1 text-[11px] text-jb-muted font-semibold">{t('quickView.indexes', { n: c.indexes.length })}</div>
          <table className="border-collapse text-[11px] font-mono">
            <tbody>
              {c.indexes.map((ix) => (
                <tr key={ix.name} className="align-top">
                  <td className="pr-3 py-px whitespace-nowrap">{ix.name}</td>
                  <td className="pr-3 py-px whitespace-nowrap text-jb-muted">{ix.unique ? 'UNIQUE' : ''}</td>
                  <td className="py-px">({ix.columns.join(', ')})</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {isTable && c.indexes && c.indexes.length === 0 && <div className="px-3 pb-2 text-[11px] text-jb-muted">{t('quickView.noIndexes')}</div>}
      {isTable && c.detailsError && (
        <div className="px-3 pb-2 text-[11px] text-jb-warn whitespace-pre-wrap">{t('quickView.detailsFailed', { error: c.detailsError })}</div>
      )}
      {isTable && c.detailsLoading && (
        <div role="status" className="flex items-center gap-2 px-3 pb-2 text-[11px] text-jb-muted">
          <Loader2 className="w-3.5 h-3.5 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          {t('quickView.detailsLoading')}
        </div>
      )}
      {/* 컬럼 코멘트는 인덱스 다음. 길면 창 전체(정의·인덱스·컬럼 코멘트)가 함께 스크롤된다 */}
      {isTable && c.columnComments && c.columnComments.length > 0 && (
        <div className="px-3 pb-2">
          <div className="pt-1 pb-1 text-[11px] text-jb-muted font-semibold">{t('quickView.columnComments', { n: c.columnComments.length })}</div>
          <div className="border border-jb-border rounded bg-jb-bg" data-testid="quick-column-comments">
            <table className="w-full border-collapse text-[11px]">
              <tbody>
                {c.columnComments.map((cc) => (
                  <tr key={cc.column} className="align-top border-b border-jb-border last:border-b-0">
                    <td className="px-2 py-px font-mono whitespace-nowrap">{cc.column}</td>
                    <td className="px-2 py-px text-jb-muted whitespace-pre-wrap break-words">{cc.comment}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
      {/* 캐시 안내는 맨 아래 (컬럼 코멘트 다음) */}
      {isTable && c.cachedAt && <div className="px-3 pb-2 text-[10px] text-jb-muted">{t('quickView.cached', { time: formatTime(c.cachedAt) })}</div>}
    </>
  );
};

/** 커서가 있는 줄의 화면 좌표 (창을 그 아래나 위에 둔다) */
export interface QuickAnchor {
  left: number;
  top: number;
  bottom: number;
}

const MIN_W = 240;
const MIN_H = 100;
const GAP = 2;
/** 사용자가 조절한 크기 (다음에 열 때도 쓴다. 앱을 다시 열면 기본 크기) */
let savedSize: { w: number; h: number } | null = null;

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(v, Math.max(lo, hi)));

/**
 * Ctrl+Q 정의 보기 창. 화면에 떠 있는 창으로 그린다 (fixed).
 * - 처음에는 커서 줄 아래(자리가 없으면 위)에 열리고, 옮기기 전까지는 에디터 스크롤을 따라간다
 * - 위쪽 막대를 끌어 옮기고, 오른쪽 아래 모서리를 끌어 크기를 바꾼다
 * - 다른 곳을 클릭하거나 Esc 를 누를 때만 닫힌다 (닫기는 Editor 가 처리)
 */
export const QuickViewWindow: React.FC<{
  monaco: any;
  loading: boolean;
  content: QuickViewContent | null;
  anchor: QuickAnchor | null;
  nodeRef: (node: HTMLDivElement | null) => void;
}> = ({ monaco, loading, content, anchor, nodeRef }) => {
  const { t } = useI18n();
  const boxRef = useRef<HTMLDivElement | null>(null);
  // 사용자가 옮긴 위치 (null 이면 커서 줄을 따라간다)
  const [moved, setMoved] = useState<{ left: number; top: number } | null>(null);
  const [size, setSize] = useState<{ w: number; h: number } | null>(savedSize);
  const [auto, setAuto] = useState<{ left: number; top: number } | null>(null);

  // 커서 줄 기준 위치: 아래에 자리가 없으면 위로, 화면 밖으로 나가지 않게
  useLayoutEffect(() => {
    const box = boxRef.current;
    if (moved || !box || !anchor) return;
    const { width, height } = box.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const below = anchor.bottom + GAP;
    const top = below + height <= vh || anchor.top - GAP - height < 0 ? below : anchor.top - GAP - height;
    const next = { left: clamp(anchor.left, 0, vw - width), top: clamp(top, 0, vh - height) };
    setAuto((a) => (a && a.left === next.left && a.top === next.top ? a : next));
  }, [anchor, moved, loading, content, size]);

  const setNode = (node: HTMLDivElement | null) => {
    boxRef.current = node;
    nodeRef(node);
  };

  // 끌기 (옮기기·크기 조절) 공통: 포인터를 잡고 움직인 만큼 반영한다
  const drag = (e: React.PointerEvent, onMove: (dx: number, dy: number, start: DOMRect) => void) => {
    if (e.button !== 0 || !boxRef.current) return;
    e.preventDefault();
    const start = boxRef.current.getBoundingClientRect();
    const x0 = e.clientX;
    const y0 = e.clientY;
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => onMove(ev.clientX - x0, ev.clientY - y0, start);
    const up = () => {
      target.removeEventListener('pointermove', move);
      target.removeEventListener('pointerup', up);
      target.removeEventListener('pointercancel', up);
    };
    target.addEventListener('pointermove', move);
    target.addEventListener('pointerup', up);
    target.addEventListener('pointercancel', up);
  };
  const onMoveStart = (e: React.PointerEvent) =>
    drag(e, (dx, dy, start) =>
      setMoved({
        left: clamp(start.left + dx, 0, window.innerWidth - start.width),
        top: clamp(start.top + dy, 0, window.innerHeight - 24),
      }),
    );
  const onResizeStart = (e: React.PointerEvent) =>
    drag(e, (dx, dy, start) => {
      const next = {
        w: Math.round(clamp(start.width + dx, MIN_W, window.innerWidth - start.left)),
        h: Math.round(clamp(start.height + dy, MIN_H, window.innerHeight - start.top)),
      };
      savedSize = next;
      setSize(next);
    });

  const at = moved ?? auto;
  return (
    <div
      ref={setNode}
      role="dialog"
      aria-label={t('quickView.title')}
      data-testid="quick-view"
      className={`fixed z-50 flex flex-col bg-jb-panel border border-jb-border rounded shadow-2xl text-[12px] text-jb-text cursor-auto ${
        size ? '' : 'min-w-[240px] max-w-[min(760px,80vw)]'
      }`}
      style={{
        left: at?.left ?? 0,
        top: at?.top ?? 0,
        // 자리를 잡기 전에는 보이지 않게 (재고 나서 보인다)
        visibility: at ? 'visible' : 'hidden',
        width: size?.w,
        height: size?.h,
      }}
      // 창 안의 휠은 창만 스크롤한다
      onWheel={(e) => e.stopPropagation()}
    >
      <div
        className="flex items-center gap-1.5 h-5 px-2 shrink-0 border-b border-jb-border text-[10px] text-jb-muted cursor-move select-none touch-none"
        onPointerDown={onMoveStart}
        title={t('quickView.moveHint')}
        data-testid="quick-view-handle"
      >
        <GripHorizontal className="w-3 h-3 shrink-0" aria-hidden="true" />
        <span className="truncate">{t('quickView.title')}</span>
      </div>
      <div className={`overflow-auto select-text ${size ? 'flex-1 min-h-0' : 'max-h-[min(480px,60vh)]'}`}>
        <QuickViewBody monaco={monaco} loading={loading} content={content} />
      </div>
      <div
        className="absolute right-0 bottom-0 w-3 h-3 cursor-nwse-resize touch-none"
        onPointerDown={onResizeStart}
        title={t('quickView.resizeHint')}
        aria-hidden="true"
        data-testid="quick-view-resize"
      >
        <svg viewBox="0 0 12 12" className="w-3 h-3 text-jb-muted" aria-hidden="true">
          <path d="M11 4 4 11M11 8 8 11" stroke="currentColor" strokeWidth="1" fill="none" />
        </svg>
      </div>
    </div>
  );
};
