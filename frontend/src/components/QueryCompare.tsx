import React, { useEffect, useRef, useState } from 'react';
import { DiffEditor, DiffOnMount } from '@monaco-editor/react';
import { ArrowLeft, ArrowRight, ChevronDown, ChevronUp, Check, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { isMac } from '../utils/keyLabel';
import type { DatabaseKind } from '../types';
import { sqlLanguageFor } from './sqlLanguage';
import { codeOf, commentRanges, isCommentChange, syncLinesEdit, type LineSpan, type SideRange, type TextSpan } from '../utils/sqlCompare';

/** 비교 창에 넣을 내용. key 가 바뀌면 새 내용으로 다시 연다 */
export interface CompareInput {
  key: number;
  left: string;
  right: string;
  /** 글자 색을 맞출 DBMS (연 탭의 접속) */
  kind: DatabaseKind;
}

interface QueryCompareProps {
  input: CompareInput | null;
  /** 에디터에 적용할 수 있는지 (에디터의 선택 영역/문장에서 연 경우) */
  canApply: boolean;
  /** 왼쪽 내용을 에디터의 원래 범위에 적용. 적용했으면 true (창을 닫는다) */
  onApply: (text: string) => boolean;
  onClose: () => void;
}

/** Monaco 차이 한 건 (DetailedLineRangeMapping) */
interface Mapping {
  original: { startLineNumber: number; endLineNumberExclusive: number };
  modified: { startLineNumber: number; endLineNumberExclusive: number };
  innerChanges?: { originalRange: any; modifiedRange: any }[] | null;
}

type Side = 'original' | 'modified';

/** 창 위치·크기 (같은 세션에서 다시 열면 이어서 쓴다) */
interface Frame {
  x: number;
  y: number;
  w: number;
  h: number;
}
let lastFrame: Frame | null = null;
const MIN_W = 420;
const MIN_H = 260;

const defaultFrame = (): Frame => {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const w = Math.min(Math.max(MIN_W, Math.round(vw * 0.8)), vw - 16);
  const h = Math.min(Math.max(MIN_H, Math.round(vh * 0.7)), vh - 16);
  return { x: Math.round((vw - w) / 2), y: Math.round((vh - h) / 3), w, h };
};

/** 화면 밖으로 나가지 않게: 제목 줄이 늘 보이고, 크기는 화면보다 크지 않다 */
const clampFrame = (f: Frame): Frame => {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const w = Math.min(Math.max(f.w, Math.min(MIN_W, vw)), vw);
  const h = Math.min(Math.max(f.h, Math.min(MIN_H, vh)), vh);
  const x = Math.min(Math.max(f.x, 0), vw - w);
  const y = Math.min(Math.max(f.y, 0), vh - Math.min(h, 32));
  return { x, y, w, h };
};

/**
 * macOS: ⌥←/⌥→ 는 단어 단위 커서 이동이고 Mac 키보드의 F7/F8 은 미디어 키(Fn 필요)라
 * 차이 복사는 ⌥⌘←/⌥⌘→, 차이 이동은 F7/F8 과 함께 ⌥⌘↓/⌥⌘↑ 도 쓴다 (키 표기는 키맵 형식: Ctrl = ⌘)
 */
const MAC = isMac();
const KEYS = MAC
  ? { next: 'F7 · Ctrl+Alt+Down', prev: 'F8 · Ctrl+Alt+Up', toRight: 'Ctrl+Alt+→', toLeft: 'Ctrl+Alt+←' }
  : { next: 'F7', prev: 'F8', toRight: 'Alt+→', toLeft: 'Alt+←' };

const span = (r: { startLineNumber: number; endLineNumberExclusive: number }): LineSpan => ({ start: r.startLineNumber, endExclusive: r.endLineNumberExclusive });

/**
 * 쿼리 비교 창: 왼쪽(에디터 선택 영역/문장)과 오른쪽(클립보드)을 나란히 비교한다. 두 쪽 모두 편집할 수 있다.
 * - 코드가 다른 곳은 강조 색, 주석(·공백)만 다른 곳은 회색으로 칠한다
 * - F7 다음 차이 / F8 이전 차이, Alt+→ 현재 차이를 오른쪽으로 복사, Alt+← 왼쪽으로 복사 (Ctrl+Z 로 되돌림)
 *   macOS 는 차이 복사가 ⌥⌘→ / ⌥⌘←, 차이 이동은 ⌥⌘↓ / ⌥⌘↑ 도 된다 (KEYS)
 * - 제목 줄을 끌어 옮기고, 오른쪽 아래 모서리를 끌어 크기를 바꾼다. 모달이 아니어서 열어 둔 채 에디터를 쓸 수 있다
 */
export const QueryCompare: React.FC<QueryCompareProps> = ({ input, canApply, onApply, onClose }) => {
  const { t } = useI18n();
  const [frame, setFrame] = useState<Frame>(() => lastFrame ?? defaultFrame());
  const [count, setCount] = useState(0);
  const [current, setCurrent] = useState(-1);
  const diffRef = useRef<any>(null);
  const monacoRef = useRef<any>(null);
  const focusedSide = useRef<Side>('original');
  // F7/F8 로 마지막에 간 차이 (커서가 그 줄에 그대로 있으면 다음/이전을 이 번호에서 센다)
  const navIdx = useRef(-1);
  const rootRef = useRef<HTMLDivElement>(null);
  const handlers = useRef({ next: () => {}, prev: () => {}, toRight: () => {}, toLeft: () => {}, close: () => {} });

  useEffect(() => {
    lastFrame = frame;
  }, [frame]);
  useEffect(() => {
    const onResize = () => setFrame((f) => clampFrame(f));
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);
  useEffect(() => {
    if (input) setFrame((f) => clampFrame(f));
    // 닫거나 새 내용으로 다시 열 때: 차이 에디터에서 모델을 먼저 떼고 버린다
    // (라이브러리가 모델을 먼저 버리면 "TextModel got disposed before DiffEditorWidget model got reset" 오류)
    return () => {
      const diff = diffRef.current;
      diffRef.current = null;
      const models = diff?.getModel?.();
      try {
        diff?.setModel?.(null);
      } catch {
        // 이미 버린 에디터
      }
      models?.original?.dispose();
      models?.modified?.dispose();
    };
  }, [input?.key]);

  const mappings = (): Mapping[] => (diffRef.current?.getDiffComputationResult?.()?.changes2 ?? []) as Mapping[];
  const editorOf = (side: Side) => (side === 'original' ? diffRef.current?.getOriginalEditor() : diffRef.current?.getModifiedEditor());

  /** 차이가 화면에 보일 줄 (빈 범위는 그 자리 앞 줄) */
  const targetLine = (side: Side, m: Mapping): number => {
    const r = m[side];
    const n = editorOf(side)?.getModel()?.getLineCount() ?? 1;
    return Math.min(Math.max(1, r.startLineNumber), n);
  };

  const goTo = (idx: number) => {
    const list = mappings();
    if (!list[idx]) return;
    navIdx.current = idx;
    setCurrent(idx);
    const side = focusedSide.current;
    const other: Side = side === 'original' ? 'modified' : 'original';
    for (const s of [other, side]) {
      const ed = editorOf(s);
      const line = targetLine(s, list[idx]);
      ed?.setPosition({ lineNumber: line, column: 1 });
      ed?.revealLineInCenterIfOutsideViewport(line);
    }
    editorOf(side)?.focus();
  };

  const step = (dir: 1 | -1) => {
    const list = mappings();
    if (list.length === 0) return;
    const side = focusedSide.current;
    const line = editorOf(side)?.getPosition()?.lineNumber ?? 1;
    const lines = list.map((m) => targetLine(side, m));
    const at = navIdx.current;
    let idx: number;
    if (at >= 0 && at < list.length && lines[at] === line) idx = (at + dir + list.length) % list.length;
    else if (dir === 1) {
      idx = lines.findIndex((l) => l > line);
      if (idx < 0) idx = 0;
    } else {
      idx = -1;
      for (let i = lines.length - 1; i >= 0; i--)
        if (lines[i] < line) {
          idx = i;
          break;
        }
      if (idx < 0) idx = list.length - 1;
    }
    goTo(idx);
  };

  /** 커서가 있는 차이 (없으면 커서 다음 차이, 그것도 없으면 마지막 차이) */
  const currentMapping = (): Mapping | null => {
    const list = mappings();
    if (list.length === 0) return null;
    const side = focusedSide.current;
    const line = editorOf(side)?.getPosition()?.lineNumber ?? 1;
    const at = navIdx.current;
    if (at >= 0 && at < list.length && targetLine(side, list[at]) === line) return list[at];
    return list.find((m) => line < Math.max(m[side].endLineNumberExclusive, m[side].startLineNumber + 1)) ?? list[list.length - 1];
  };

  /** 현재 차이를 from 쪽 내용으로 반대쪽에 덮어쓴다 (반대쪽 에디터의 되돌리기 기록에 남는다) */
  const sync = (from: Side) => {
    const m = currentMapping();
    const to: Side = from === 'original' ? 'modified' : 'original';
    const src = editorOf(from)?.getModel();
    const dstEditor = editorOf(to);
    const dst = dstEditor?.getModel();
    if (!m || !src || !dst) return;
    const edit = syncLinesEdit(src.getLinesContent(), span(m[from]), dst.getLinesContent(), span(m[to]), dst.getEOL());
    if (!edit) return;
    const monaco = monacoRef.current;
    dstEditor.pushUndoStop();
    dstEditor.executeEdits('query-compare', [
      { range: new monaco.Range(edit.startLine, edit.startColumn, edit.endLine, edit.endColumn), text: edit.text, forceMoveMarkers: true },
    ]);
    dstEditor.pushUndoStop();
  };

  handlers.current = {
    next: () => step(1),
    prev: () => step(-1),
    toRight: () => sync('original'),
    toLeft: () => sync('modified'),
    close: onClose,
  };

  /**
   * 차이 칠하기: 코드가 다르면 강조 색, 주석·공백만 다르면 회색.
   * - 차이 한 건(줄 묶음)의 양쪽에서 주석을 빼고 공백을 줄인 코드가 같으면 그 차이 전체가 회색
   * - 아니면 글자 차이마다 판정한다 (양쪽 모두 주석 안의 차이만 회색. 주석 기호를 지우거나 코드를 주석으로 덮은 것은 코드 차이)
   * - 줄은 그 줄에 코드 차이가 하나라도 있으면 강조 색, 주석 차이만 있으면 회색
   */
  const paint = (collections: { original: any; modified: any }) => {
    const diff = diffRef.current;
    const monaco = monacoRef.current;
    if (!diff || !monaco) return;
    const list = mappings();
    const models = { original: diff.getOriginalEditor().getModel(), modified: diff.getModifiedEditor().getModel() };
    if (!models.original || !models.modified) return;
    const text = { original: models.original.getValue() as string, modified: models.modified.getValue() as string };
    const comments: Record<Side, TextSpan[]> = { original: commentRanges(text.original), modified: commentRanges(text.modified) };
    const decos: Record<Side, any[]> = { original: [], modified: [] };
    const sides: Side[] = ['original', 'modified'];
    const at = (s: Side, pos: any): number => models[s].getOffsetAt(pos);
    const side = (s: Side, r: any): SideRange => ({ sql: text[s], comments: comments[s], start: at(s, r.getStartPosition()), end: at(s, r.getEndPosition()) });
    /** 줄 범위 [from, toExclusive) 의 문서 오프셋 범위 */
    const linesOffsets = (s: Side, from: number, toExclusive: number): [number, number] =>
      from < toExclusive
        ? [at(s, { lineNumber: from, column: 1 }), at(s, { lineNumber: toExclusive - 1, column: models[s].getLineMaxColumn(toExclusive - 1) })]
        : [0, 0];
    const lineCode = (s: Side, line: number): string => codeOf(text[s], comments[s], ...linesOffsets(s, line, line + 1));
    for (const m of list) {
      const blockIsComment = codeOf(text.original, comments.original, ...linesOffsets('original', m.original.startLineNumber, m.original.endLineNumberExclusive)) ===
        codeOf(text.modified, comments.modified, ...linesOffsets('modified', m.modified.startLineNumber, m.modified.endLineNumberExclusive));
      const lineKind: Record<Side, Map<number, 'code' | 'cmt'>> = { original: new Map(), modified: new Map() };
      const mark = (s: Side, r: any, kind: 'code' | 'cmt') => {
        // 다음 줄 1열에서 끝나는 범위는 그 줄을 건드리지 않는다
        const last = r.endLineNumber > r.startLineNumber && r.endColumn === 1 ? r.endLineNumber - 1 : r.endLineNumber;
        for (let l = r.startLineNumber; l <= last; l++) if (lineKind[s].get(l) !== 'code') lineKind[s].set(l, kind);
      };
      for (const c of m.innerChanges ?? []) {
        const kind = blockIsComment || isCommentChange(side('original', c.originalRange), side('modified', c.modifiedRange)) ? 'cmt' : 'code';
        for (const s of sides) {
          const r = s === 'original' ? c.originalRange : c.modifiedRange;
          mark(s, r, kind);
          if (!r.isEmpty()) decos[s].push({ range: r, options: { inlineClassName: kind === 'cmt' ? 'cmp-chg-cmt' : 'cmp-chg' } });
        }
      }
      for (const s of sides) {
        for (let l = m[s].startLineNumber; l < m[s].endLineNumberExclusive; l++) {
          // 글자 차이가 닿지 않은 줄(통째로 넣거나 뺀 줄 등): 주석·빈 줄이면 회색
          const kind = blockIsComment ? 'cmt' : lineKind[s].get(l) ?? (lineCode(s, l) === '' ? 'cmt' : 'code');
          decos[s].push({
            range: new monaco.Range(l, 1, l, 1),
            options: {
              isWholeLine: true,
              className: kind === 'cmt' ? 'cmp-line-cmt' : 'cmp-line',
              linesDecorationsClassName: kind === 'cmt' ? 'cmp-gutter-cmt' : 'cmp-gutter',
              overviewRuler: { color: kind === 'cmt' ? '#9ba0a8' : '#336fe6', position: monaco.editor.OverviewRulerLane.Full },
            },
          });
        }
      }
    }
    collections.original.set(decos.original);
    collections.modified.set(decos.modified);
    setCount(list.length);
    if (navIdx.current >= list.length) navIdx.current = -1;
    setCurrent((c) => (c >= list.length ? -1 : c));
  };

  const handleMount: DiffOnMount = (diff, monaco) => {
    diffRef.current = diff;
    monacoRef.current = monaco;
    const original = diff.getOriginalEditor();
    const modified = diff.getModifiedEditor();
    const collections = { original: original.createDecorationsCollection(), modified: modified.createDecorationsCollection() };
    diff.onDidUpdateDiff(() => paint(collections));
    const whenFree = '!findWidgetVisible && !suggestWidgetVisible';
    for (const [side, ed] of [
      ['original', original],
      ['modified', modified],
    ] as const) {
      ed.onDidFocusEditorText(() => {
        focusedSide.current = side;
      });
      ed.addCommand(monaco.KeyCode.F7, () => handlers.current.next());
      ed.addCommand(monaco.KeyCode.F8, () => handlers.current.prev());
      // macOS 는 ⌥⌘ (⌥←/⌥→ 는 단어 이동으로 둔다), 그 밖은 Alt
      const copyMods = MAC ? monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt : monaco.KeyMod.Alt;
      ed.addCommand(copyMods | monaco.KeyCode.RightArrow, () => handlers.current.toRight());
      ed.addCommand(copyMods | monaco.KeyCode.LeftArrow, () => handlers.current.toLeft());
      if (MAC) {
        ed.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt | monaco.KeyCode.DownArrow, () => handlers.current.next());
        ed.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt | monaco.KeyCode.UpArrow, () => handlers.current.prev());
      }
      ed.addCommand(monaco.KeyCode.Escape, () => handlers.current.close(), whenFree);
    }
    original.focus();
  };

  // 버튼에 포커스가 있을 때도 같은 키
  const onKeyDown = (e: React.KeyboardEvent) => {
    if ((e.target as HTMLElement).closest('.monaco-editor')) return;
    const plain = !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey;
    // 차이 복사 키: macOS 는 ⌥⌘, 그 밖은 Alt
    const alt = MAC ? e.altKey && e.metaKey && !e.ctrlKey && !e.shiftKey : e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey;
    let run: (() => void) | null = null;
    if (plain && e.key === 'F7') run = handlers.current.next;
    else if (plain && e.key === 'F8') run = handlers.current.prev;
    else if (MAC && alt && e.key === 'ArrowDown') run = handlers.current.next;
    else if (MAC && alt && e.key === 'ArrowUp') run = handlers.current.prev;
    else if (alt && e.key === 'ArrowRight') run = handlers.current.toRight;
    else if (alt && e.key === 'ArrowLeft') run = handlers.current.toLeft;
    else if (plain && e.key === 'Escape') run = handlers.current.close;
    if (run) {
      e.preventDefault();
      e.stopPropagation();
      run();
    }
  };

  // 제목 줄 끌기(이동)와 모서리 끌기(크기)
  const drag = (e: React.PointerEvent, mode: 'move' | 'e' | 's' | 'se') => {
    if (e.button !== 0) return;
    if (mode === 'move' && (e.target as HTMLElement).closest('button')) return;
    e.preventDefault();
    const start = { px: e.clientX, py: e.clientY, ...frame };
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    document.body.style.userSelect = 'none';
    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - start.px;
      const dy = ev.clientY - start.py;
      setFrame(
        clampFrame(
          mode === 'move'
            ? { x: start.x + dx, y: start.y + dy, w: start.w, h: start.h }
            : {
                x: start.x,
                y: start.y,
                w: mode === 's' ? start.w : Math.min(start.w + dx, window.innerWidth - start.x),
                h: mode === 'e' ? start.h : Math.min(start.h + dy, window.innerHeight - start.y),
              },
        ),
      );
    };
    const onUp = () => {
      document.body.style.userSelect = '';
      el.removeEventListener('pointermove', onMove);
      el.removeEventListener('pointerup', onUp);
      el.removeEventListener('pointercancel', onUp);
    };
    el.addEventListener('pointermove', onMove);
    el.addEventListener('pointerup', onUp);
    el.addEventListener('pointercancel', onUp);
  };

  if (!input) return null;

  const apply = () => {
    const text = diffRef.current?.getOriginalEditor()?.getValue();
    if (typeof text === 'string') onApply(text);
  };

  const btn = 'h-6 px-2 inline-flex items-center gap-1 rounded hover:bg-jb-hover focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent disabled:opacity-40 disabled:hover:bg-transparent';
  const status = count === 0 ? t('qcompare.noDiff') : current >= 0 ? t('qcompare.position', { n: current + 1, total: count }) : t('qcompare.count', { total: count });

  return (
    <div
      ref={rootRef}
      role="dialog"
      aria-label={t('qcompare.title')}
      data-query-compare
      onKeyDown={onKeyDown}
      className="fixed z-40 flex flex-col bg-jb-panel border border-jb-border rounded-lg shadow-2xl text-xs text-jb-text overflow-hidden animate-[msgIn_120ms_ease-out]"
      style={{ left: frame.x, top: frame.y, width: frame.w, height: frame.h }}
    >
      <div
        onPointerDown={(e) => drag(e, 'move')}
        onDoubleClick={(e) => !(e.target as HTMLElement).closest('button') && setFrame(defaultFrame())}
        title={t('compare.dragHint')}
        className="flex items-center gap-1 px-2 h-8 shrink-0 border-b border-jb-border bg-jb-header cursor-move select-none touch-none"
      >
        <span className="font-semibold mr-2 truncate">{t('qcompare.title')}</span>
        <span className="text-jb-muted truncate" aria-live="polite">{status}</span>
        <div className="flex-1" />
        <button type="button" className={btn} onClick={() => handlers.current.prev()} disabled={count === 0} title={t('qcompare.prev', { key: KEYS.prev })}>
          <ChevronUp className="w-3.5 h-3.5" />
          <span className="hidden sm:inline">F8</span>
        </button>
        <button type="button" className={btn} onClick={() => handlers.current.next()} disabled={count === 0} title={t('qcompare.next', { key: KEYS.next })}>
          <ChevronDown className="w-3.5 h-3.5" />
          <span className="hidden sm:inline">F7</span>
        </button>
        <button type="button" className={btn} onClick={() => handlers.current.toRight()} disabled={count === 0} title={t('qcompare.toRight', { key: KEYS.toRight })}>
          <ArrowRight className="w-3.5 h-3.5" />
        </button>
        <button type="button" className={btn} onClick={() => handlers.current.toLeft()} disabled={count === 0} title={t('qcompare.toLeft', { key: KEYS.toLeft })}>
          <ArrowLeft className="w-3.5 h-3.5" />
        </button>
        <button type="button" className={btn} onClick={apply} disabled={!canApply} title={canApply ? t('qcompare.applyTitle') : t('qcompare.applyUnavailable')}>
          <Check className="w-3.5 h-3.5" />
          <span>{t('qcompare.apply')}</span>
        </button>
        <button type="button" className={btn} onClick={onClose} title={t('qcompare.close')} aria-label={t('qcompare.close')}>
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
      <div className="flex shrink-0 text-jb-muted border-b border-jb-border">
        <div className="flex-1 px-3 py-0.5 truncate">{t('qcompare.left')}</div>
        <div className="flex-1 px-3 py-0.5 truncate">{t('qcompare.right')}</div>
      </div>
      <div className="flex-1 min-h-0">
        <DiffEditor
          key={input.key}
          height="100%"
          language={sqlLanguageFor(input.kind)}
          theme="db-dark"
          original={input.left}
          modified={input.right}
          onMount={handleMount}
          keepCurrentOriginalModel
          keepCurrentModifiedModel
          options={{
            originalEditable: true,
            renderSideBySide: true,
            // 좁은 창에서도 나란히 (기본은 좁으면 위아래 한 줄 보기로 바뀐다)
            useInlineViewWhenSpaceIsLimited: false,
            renderIndicators: false,
            renderMarginRevertIcon: false,
            enableSplitViewResizing: true,
            minimap: { enabled: false },
            automaticLayout: true,
            fontSize: 12,
            scrollBeyondLastLine: false,
            selectionHighlight: false,
            occurrencesHighlight: 'off',
          }}
        />
      </div>
      {/* 크기 조절 손잡이: 오른쪽, 아래, 오른쪽 아래 모서리 (행 비교 창과 같은 방식) */}
      <div aria-hidden="true" onPointerDown={(e) => drag(e, 'e')} className="absolute z-20 top-0 right-0 w-1 h-full cursor-ew-resize touch-none hover:bg-jb-accent/40" />
      <div aria-hidden="true" onPointerDown={(e) => drag(e, 's')} className="absolute z-20 bottom-0 left-0 h-1.5 w-full cursor-ns-resize touch-none hover:bg-jb-accent/40" />
      <div
        aria-hidden="true"
        onPointerDown={(e) => drag(e, 'se')}
        title={t('compare.resizeHint')}
        className="absolute z-20 bottom-0 right-0 w-4 h-4 cursor-nwse-resize touch-none"
      />
    </div>
  );
};
