import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Copy, Download, GitCompareArrows, Search, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { useMessage } from './MessageDialog';
import { GotoColumn } from './GotoColumn';
import { rawOf, textOf } from '../utils/dataValue';
import { JsonTokenKind, tokenizeJsonLine } from '../utils/jsonTokens';
import { saveTextFile } from '../utils/exportResult';
import { useStableCallback } from '../utils/useStableCallback';
import { CompareColumn, CompareRecord, compareRecords, toCompareJson, toCompareMarkdown, toRecordJsonViews } from '../utils/rowCompare';
import { localizeServerNote } from '../utils/serverNotes';

type View = 'table' | 'json';

/** 이동/크기 조절한 팝업 위치 (px, 화면 기준). null 이면 가운데 기본 크기 */
interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}
type DragMode = 'move' | 'e' | 's' | 'se';

const MIN_W = 360;
const MIN_H = 220;
/** 팝업을 화면 밖으로 옮겨도 제목 막대를 다시 잡을 수 있게 남겨 둘 너비/높이 */
const KEEP_VISIBLE = 80;

/** 제목 막대가 화면 안에 남도록 위치를, 화면을 넘지 않도록 크기를 맞춘다 */
const clampRect = (r: Rect): Rect => {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const w = Math.min(Math.max(MIN_W, r.w), vw);
  const h = Math.min(Math.max(MIN_H, r.h), vh);
  return {
    w,
    h,
    x: Math.min(Math.max(r.x, KEEP_VISIBLE - w), vw - KEEP_VISIBLE),
    y: Math.min(Math.max(r.y, 0), vh - 32),
  };
};

const JSON_TOKEN_CLASS: Record<JsonTokenKind, string> = {
  key: 'text-jb-syntax-key',
  string: 'text-jb-syntax-string',
  number: 'text-jb-syntax-number',
  literal: 'text-jb-syntax-keyword',
  punct: 'text-jb-syntax-text',
  text: '',
};

interface RowCompareModalProps {
  columns: CompareColumn[];
  records: CompareRecord[];
  onClose: () => void;
}

/** 그리드에서 선택한 여러 행을 컬럼 단위로 세로 비교하는 팝업 */
export const RowCompareModal: React.FC<RowCompareModalProps> = ({ columns, records, onClose }) => {
  const { t } = useI18n();
  const message = useMessage();
  const [view, setView] = useState<View>('table');
  const [diffOnly, setDiffOnly] = useState(false);
  const [copied, setCopied] = useState<'md' | 'json' | null>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const close = useStableCallback(onClose);
  const dialogRef = useRef<HTMLDivElement>(null);
  const [rect, setRect] = useState<Rect | null>(null);
  // 컬럼 검색/이동 (그리드의 Ctrl+O 와 같은 목록). 고른 컬럼 줄로 스크롤하고 잠시 강조한다
  const [gotoOpen, setGotoOpen] = useState(false);
  const gotoOpenRef = useRef(false);
  gotoOpenRef.current = gotoOpen;
  const [focusCol, setFocusCol] = useState<number | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);

  // 창 크기가 바뀌면 팝업이 화면 안에 남도록 다시 맞춘다
  useEffect(() => {
    if (!rect) return;
    const onResize = () => setRect((r) => (r ? clampRect(r) : r));
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, [rect !== null]); // eslint-disable-line react-hooks/exhaustive-deps

  /** 제목 막대 끌기(move) 또는 오른쪽/아래/모서리 손잡이로 크기 조절 */
  const startDrag = (e: React.PointerEvent, mode: DragMode) => {
    if (e.button !== 0 || !dialogRef.current) return;
    if (mode === 'move' && (e.target as HTMLElement).closest('button')) return; // 닫기 버튼 클릭은 그대로
    e.preventDefault();
    const b = dialogRef.current.getBoundingClientRect();
    const start: Rect = rect ?? { x: b.left, y: b.top, w: b.width, h: b.height };
    const sx = e.clientX;
    const sy = e.clientY;
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    document.body.style.userSelect = 'none';
    const move = (ev: PointerEvent) => {
      const dx = ev.clientX - sx;
      const dy = ev.clientY - sy;
      setRect(
        clampRect(
          mode === 'move'
            ? { ...start, x: start.x + dx, y: start.y + dy }
            : {
                ...start,
                w: mode === 's' ? start.w : start.w + dx,
                h: mode === 'e' ? start.h : start.h + dy,
              },
        ),
      );
    };
    const up = () => {
      target.removeEventListener('pointermove', move);
      target.removeEventListener('pointerup', up);
      target.removeEventListener('pointercancel', up);
      document.body.style.userSelect = '';
    };
    target.addEventListener('pointermove', move);
    target.addEventListener('pointerup', up);
    target.addEventListener('pointercancel', up);
  };

  const cmp = useMemo(() => compareRecords(columns, records), [columns, records]);
  const lines = diffOnly ? cmp.lines.filter((l) => !l.equal) : cmp.lines;
  const json = useMemo(() => toCompareJson(cmp, diffOnly), [cmp, diffOnly]);
  const jsonViews = useMemo(() => toRecordJsonViews(cmp, diffOnly), [cmp, diffOnly]);
  const markdown = () =>
    toCompareMarkdown(cmp, diffOnly, {
      title: t('compare.title'),
      records: t('compare.records'),
      different: t('compare.differentColumns'),
      column: t('compare.column'),
      allEqual: t('compare.allEqual'),
    });

  useEffect(() => {
    closeRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      // 컬럼 이동 목록이 열려 있으면 Esc 는 그 목록만 닫는다 (목록이 직접 처리)
      if (e.key === 'Escape' && !gotoOpenRef.current) {
        e.preventDefault();
        e.stopPropagation();
        close();
      } else if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'o') {
        // Ctrl+O: 컬럼 검색/이동 (브라우저의 파일 열기와 그리드의 Ctrl+O 대신)
        e.preventDefault();
        e.stopPropagation();
        setGotoOpen(true);
      }
    };
    // 캡처 단계: 그리드/에디터 단축키보다 먼저 처리
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [close]);

  // 고른 컬럼으로 이동: 표 보기로 바꾸고, 다른 컬럼만 보기에서 숨은 컬럼이면 필터를 끈다
  const gotoColumn = (col: number) => {
    setGotoOpen(false);
    setView('table');
    if (diffOnly && cmp.lines.some((l) => l.col === col && l.equal)) setDiffOnly(false);
    setFocusCol(col);
  };
  useEffect(() => {
    if (focusCol === null || view !== 'table') return;
    bodyRef.current?.querySelector(`[data-col="${focusCol}"]`)?.scrollIntoView({ block: 'center', inline: 'nearest' });
    const timer = setTimeout(() => setFocusCol(null), 1500);
    return () => clearTimeout(timer);
  }, [focusCol, view, diffOnly]);

  const copy = (kind: 'md' | 'json') => {
    navigator.clipboard?.writeText(kind === 'md' ? markdown() : json).then(() => {
      setCopied(kind);
      setTimeout(() => setCopied(null), 1500);
    });
  };

  const saveMd = async () => {
    try {
      const path = await saveTextFile('row-compare', 'md', markdown());
      if (path) message.success(t('compare.saved', { path }));
    } catch (err) {
      message.error(t('compare.saveFailed'), localizeServerNote(err instanceof Error ? err.message : String(err), t));
    }
  };

  const tabBtn = (v: View, label: string) => (
    <button
      role="tab"
      aria-selected={view === v}
      onClick={() => setView(v)}
      className={`px-2.5 h-7 border-b-2 ${view === v ? 'border-jb-accent text-jb-text' : 'border-transparent text-jb-muted hover:text-jb-text'}`}
    >
      {label}
    </button>
  );
  const toolBtn = 'flex items-center space-x-1 px-2.5 py-1 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover focus-visible:outline focus-visible:outline-2 focus-visible:outline-jb-accent';

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-[2px] p-4"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="row-compare-title"
        style={rect ? { left: rect.x, top: rect.y, width: rect.w, height: rect.h } : undefined}
        className={`${
          rect ? 'absolute' : 'relative w-full max-w-5xl max-h-[85vh]'
        } flex flex-col bg-jb-panel border border-jb-border rounded-lg shadow-2xl overflow-hidden text-xs text-jb-text animate-[msgIn_120ms_ease-out]`}
      >
        {/* 제목: 끌어서 이동, 더블클릭하면 가운데 기본 크기로 */}
        <div
          onPointerDown={(e) => startDrag(e, 'move')}
          onDoubleClick={(e) => !(e.target as HTMLElement).closest('button') && setRect(null)}
          title={t('compare.dragHint')}
          className="flex items-center px-3 py-2 border-b border-jb-border space-x-2 cursor-move touch-none"
        >
          <GitCompareArrows className="w-4 h-4 text-jb-icon shrink-0" />
          <h3 id="row-compare-title" className="text-sm font-semibold">{t('compare.title')}</h3>
          <span className="flex-1 min-w-0 truncate text-[11px] text-jb-muted">
            {t('compare.summary', { rows: cmp.records.length, diff: cmp.diffCount, cols: cmp.columns.length })}
          </span>
          <button ref={closeRef} onClick={onClose} title={t('common.close')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* 보기 전환 / 필터 */}
        <div className="flex flex-wrap items-center justify-between gap-y-1 px-3 border-b border-jb-border">
          <div role="tablist" className="flex items-center">
            {tabBtn('table', t('compare.viewTable'))}
            {tabBtn('json', 'JSON')}
          </div>
          <div className="flex items-center space-x-3">
          <button
            onClick={() => setGotoOpen(true)}
            title={t('compare.gotoColumn')}
            className="flex items-center space-x-1 px-1.5 py-0.5 rounded text-[11px] text-jb-muted hover:text-jb-text hover:bg-jb-hover focus-visible:outline focus-visible:outline-2 focus-visible:outline-jb-accent"
          >
            <Search className="w-3.5 h-3.5" />
            <span>{t('compare.gotoColumn')}</span>
          </button>
          <label className="flex items-center space-x-1.5 text-[11px] text-jb-muted cursor-pointer py-1">
            <input type="checkbox" checked={diffOnly} onChange={(e) => setDiffOnly(e.target.checked)} className="accent-jb-accent" />
            <span>{t('compare.diffOnly')}</span>
          </label>
          </div>
        </div>

        {/* 본문 */}
        <div ref={bodyRef} className="relative flex-1 min-h-0 overflow-auto bg-jb-bg select-text">
          {view === 'table' ? (
            lines.length === 0 ? (
              <div className="p-6 text-center text-jb-muted">{t('compare.allEqual')}</div>
            ) : (
              <table className="border-collapse text-[11px] font-mono text-left">
                <thead className="sticky top-0 z-10 bg-jb-panel text-jb-muted">
                  <tr>
                    <th className="sticky left-0 z-20 bg-jb-panel p-1.5 border-r border-b border-jb-border font-sans font-semibold text-[10px] min-w-[140px]">
                      {t('compare.column')}
                    </th>
                    {cmp.records.map((r, i) => (
                      <th key={i} className="p-1.5 border-r border-b border-jb-border font-semibold text-jb-text min-w-[160px] max-w-[320px]">
                        {r.label}
                        {i === 0 && <span className="ml-1.5 font-sans font-normal text-[10px] text-jb-muted">{t('compare.baseline')}</span>}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {lines.map((l) => (
                    <tr
                      key={l.col}
                      data-col={l.col}
                      // 이동한 컬럼 강조: 고정 열(컬럼명)이 줄의 outline 을 덮으므로 칸마다 안쪽 테두리로 그린다 (index.css)
                      className={`border-b border-jb-border/40 align-top ${focusCol === l.col ? 'compare-focus-row' : ''}`}
                    >
                      <th
                        scope="row"
                        title={l.type}
                        className={`sticky left-0 bg-jb-panel p-1.5 border-r border-jb-border font-semibold text-left whitespace-nowrap ${
                          l.equal ? 'text-jb-muted' : 'text-jb-warn'
                        }`}
                      >
                        <span aria-hidden="true" className="inline-block w-3">{l.equal ? '' : '≠'}</span>
                        {l.name}
                        {!l.equal && <span className="sr-only"> ({t('compare.different')})</span>}
                      </th>
                      {cmp.records.map((r, i) => {
                        const v = r.values[l.col] ?? { type: 'Null' as const };
                        // 다른 컬럼은 기준(첫 번째 레코드) 칸도 함께 강조
                        const hit = l.differs[i] || (i === 0 && !l.equal);
                        return (
                          <td
                            key={i}
                            className={`p-1.5 border-r border-jb-border/40 max-w-[320px] whitespace-pre-wrap break-words ${
                              hit ? 'bg-jb-warn/15 text-jb-text font-semibold' : !l.equal ? 'bg-jb-warn/5 text-jb-text' : 'text-jb-text/80'
                            }`}
                          >
                            {rawOf(v) === null ? <span className="text-jb-muted italic text-[10px]">null</span> : textOf(v)}
                          </td>
                        );
                      })}
                    </tr>
                  ))}
                </tbody>
              </table>
            )
          ) : (
            // 레코드별 JSON View 를 가로로 나란히. 세로 스크롤은 함께, 가로로 긴 줄은 칸마다 스크롤
            <div className="flex min-w-full w-max">
              {cmp.records.map((r, i) => (
                <div key={i} className="flex-1 min-w-[240px] max-w-[480px] border-r border-jb-border">
                  <div className="sticky top-0 z-10 px-3 py-1 bg-jb-panel border-b border-jb-border font-mono text-[11px] font-semibold">
                    {r.label}
                    {i === 0 && <span className="ml-1.5 font-sans font-normal text-[10px] text-jb-muted">{t('compare.baseline')}</span>}
                  </div>
                  <pre className="py-2 overflow-x-auto font-mono text-[11px] leading-relaxed text-jb-syntax-text">
                    {jsonViews[i].map((line, k) => (
                      <div key={k} className={`px-3 w-max min-w-full ${line.diff ? 'bg-jb-warn/15' : ''}`}>
                        {tokenizeJsonLine(line.text).map((tok, n) => (
                          <span key={n} className={JSON_TOKEN_CLASS[tok.kind]}>
                            {tok.text}
                          </span>
                        ))}
                        {line.text === '' && ' '}
                      </div>
                    ))}
                  </pre>
                </div>
              ))}
            </div>
          )}
        </div>

        {gotoOpen && (
          <GotoColumn
            columns={columns.map((c) => ({ name: c.name, type: c.type }))}
            currentCol={focusCol ?? 0}
            onPick={gotoColumn}
            onClose={() => setGotoOpen(false)}
          />
        )}

        {/* 내보내기 */}
        <div className="flex flex-wrap items-center justify-end gap-2 px-3 py-2 border-t border-jb-border">
          {view === 'json' && (
            <button onClick={() => copy('json')} className={toolBtn}>
              {copied === 'json' ? <Check className="w-3.5 h-3.5 text-jb-success" /> : <Copy className="w-3.5 h-3.5" />}
              <span>{copied === 'json' ? t('common.copied') : t('compare.copyJson')}</span>
            </button>
          )}
          <button onClick={() => copy('md')} className={toolBtn}>
            {copied === 'md' ? <Check className="w-3.5 h-3.5 text-jb-success" /> : <Copy className="w-3.5 h-3.5" />}
            <span>{copied === 'md' ? t('common.copied') : t('compare.copyMarkdown')}</span>
          </button>
          <button onClick={saveMd} className={toolBtn}>
            <Download className="w-3.5 h-3.5" />
            <span>{t('compare.saveMarkdown')}</span>
          </button>
        </div>

        {/* 크기 조절 손잡이: 오른쪽, 아래, 오른쪽 아래 모서리 */}
        <div aria-hidden="true" onPointerDown={(e) => startDrag(e, 'e')} className="absolute top-0 right-0 w-1 h-full cursor-ew-resize touch-none hover:bg-jb-accent/40" />
        <div aria-hidden="true" onPointerDown={(e) => startDrag(e, 's')} className="absolute bottom-0 left-0 h-1.5 w-full cursor-ns-resize touch-none hover:bg-jb-accent/40" />
        <div
          aria-hidden="true"
          onPointerDown={(e) => startDrag(e, 'se')}
          title={t('compare.resizeHint')}
          className="absolute bottom-0 right-0 w-3 h-3 cursor-nwse-resize touch-none"
        />
      </div>
    </div>
  );
};
