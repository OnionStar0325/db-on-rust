import React, { useEffect, useMemo, useRef, useState } from 'react';
import { JsonTokenKind, tokenizeJsonLine } from '../utils/jsonTokens';
import {
  ArrowLeftRight,
  Code,
  CheckCircle2,
  Copy,
  Check,
  ChevronRight,
  ChevronLeft,
  Search
} from 'lucide-react';
import { SelectedCell } from '../types';
import { GRID_GOTO_COLUMN_EVENT, GridGotoColumnDetail, gridGotoTarget, makeMatcher, recordToJsonLines } from '../utils/recordJson';
import { useI18n } from '../i18n';
import { useSettings } from '../settings';

interface RightPanelProps {
  isOpen: boolean;
  onToggle: () => void;
  selectedCellData: SelectedCell | null;
  applySql: string | null;
  applyError: string | null;
  onExecuteApply: () => void;
  isProduction?: boolean;
}

/** JSON View 토큰 종류별 색상: 노드명과 값(문자열/숫자/true·false·null)을 구분한다 */
const JSON_TOKEN_CLASS: Record<JsonTokenKind, string> = {
  key: 'text-jb-syntax-key',
  string: 'text-jb-syntax-string',
  number: 'text-jb-syntax-number',
  literal: 'text-jb-syntax-keyword',
  punct: 'text-jb-syntax-text',
  text: '',
};

export const RightPanel: React.FC<RightPanelProps> = ({
  isOpen,
  onToggle,
  selectedCellData,
  applySql,
  applyError,
  onExecuteApply,
  isProduction = false,
}) => {
  const { t } = useI18n();
  const { settings, setEditor } = useSettings();
  const wrap = settings.editor.jsonWrap ?? false;
  const syncGrid = settings.editor.jsonSyncGrid ?? true;
  const [activeTab, setActiveTab] = useState<'json' | 'apply'>('json');
  const [copied, setCopied] = useState<boolean>(false);
  const [searchPath, setSearchPath] = useState<string>('');
  const jsonScrollRef = useRef<HTMLDivElement>(null);
  const search = useMemo(() => makeMatcher(searchPath), [searchPath]);
  /** 마지막으로 누른 JSON 줄 (같은 레코드를 보는 동안 강조). key 는 그 레코드의 JSON 전체 */
  const [picked, setPicked] = useState<{ index: number; key: string } | null>(null);

  // 셀을 선택하면 레코드 JSON 안에서 해당 컬럼 영역이 보이도록 스크롤
  useEffect(() => {
    jsonScrollRef.current?.querySelector('[data-hl="1"]')?.scrollIntoView({ block: 'nearest' });
  }, [selectedCellData]);

  if (!isOpen) {
    return (
      <div
        onClick={onToggle}
        className="w-7 bg-jb-panel border-l border-jb-border flex flex-col items-center py-3 cursor-pointer hover:bg-jb-hover text-jb-muted hover:text-jb-text transition select-none"
        title={t('right.openTitle')}
      >
        <ChevronLeft className="w-4 h-4 mb-3" />
        <span className="[writing-mode:vertical-rl] text-[11px] font-semibold tracking-wider uppercase">
          {t('right.inspector')}
        </span>
      </div>
    );
  }

  // JSON 데이터 계산: 클릭한 셀이 속한 레코드 전체(검색어가 있으면 일치하는 노드만), 선택한 컬럼 영역은 강조
  const filtering = !!search.matcher;
  // 선택한 셀이 없으면 비워 둔다
  const jsonLines = selectedCellData ? recordToJsonLines(selectedCellData.record, selectedCellData.colName, search.matcher) : [];
  const jsonContent = jsonLines.map((l) => l.text).join('\n');

  // 한 줄을 노드명/값 종류별 색으로 나누고, 검색과 일치한 부분은 <mark> 로 강조
  const renderText = (text: string): React.ReactNode => {
    if (!text) return ' ';
    // 검색 일치 구간 [시작, 끝)
    const marks: [number, number][] = [];
    const hl = search.matcher?.highlight;
    if (hl) {
      for (const m of text.matchAll(hl)) {
        if (!m[0]) continue;
        const idx = m.index ?? 0;
        marks.push([idx, idx + m[0].length]);
      }
    }
    const inMark = (pos: number) => marks.some(([a, b]) => pos >= a && pos < b);
    const parts: React.ReactNode[] = [];
    let pos = 0;
    for (const tok of tokenizeJsonLine(text)) {
      const end = pos + tok.text.length;
      // 토큰을 검색 일치 경계에서 다시 자른다
      const cuts = new Set([pos, end]);
      for (const [a, b] of marks) {
        if (a > pos && a < end) cuts.add(a);
        if (b > pos && b < end) cuts.add(b);
      }
      const points = [...cuts].sort((x, y) => x - y);
      for (let k = 0; k < points.length - 1; k++) {
        const [a, b] = [points[k], points[k + 1]];
        const piece = text.slice(a, b);
        const cls = JSON_TOKEN_CLASS[tok.kind];
        parts.push(
          inMark(a) ? (
            <mark key={a} className={`bg-jb-accent/40 rounded-sm ${cls}`}>
              {piece}
            </mark>
          ) : (
            <span key={a} className={cls}>
              {piece}
            </span>
          ),
        );
      }
      pos = end;
    }
    return parts;
  };

  const handleCopy = (text: string) => {
    navigator.clipboard.writeText(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  return (
    <aside data-find-scope className="w-full bg-jb-panel border-l border-jb-border flex flex-col h-full select-none text-xs">
      {/* 상단 탭 헤더 */}
      <div className="h-9 px-2 flex items-center justify-between border-b border-jb-border bg-jb-header font-medium">
        <div className="flex items-center space-x-1">
          <button
            onClick={() => setActiveTab('json')}
            className={`flex items-center space-x-1 px-2.5 py-1.5 text-xs rounded transition ${
              activeTab === 'json' ? 'bg-jb-bg text-jb-accent font-semibold shadow-sm' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <Code className="w-3.5 h-3.5" />
            <span>{t('right.tabJson')}</span>
          </button>

          <button
            onClick={() => setActiveTab('apply')}
            className={`flex items-center space-x-1 px-2.5 py-1.5 text-xs rounded relative transition ${
              activeTab === 'apply' ? 'bg-jb-bg text-jb-warn font-semibold shadow-sm' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <CheckCircle2 className="w-3.5 h-3.5" />
            <span>{t('right.tabApply')}</span>
            {applySql && <span className="w-1.5 h-1.5 rounded-full bg-jb-grid-edited absolute top-1 right-1"></span>}
          </button>
        </div>

        <button
          onClick={onToggle}
          title={t('right.closeTitle')}
          className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
        >
          <ChevronRight className="w-4 h-4" />
        </button>
      </div>

      {/* 탭 1: JSON-VIEW */}
      {activeTab === 'json' && (
        <div className="flex-1 flex flex-col overflow-hidden bg-jb-bg">
          {/* JSON 검색 바 */}
          <div className="p-2 border-b border-jb-border bg-jb-panel flex items-center space-x-1.5">
            <Search className="w-3.5 h-3.5 text-jb-muted" />
            <input
              data-find-input
              type="text"
              placeholder={t('right.jsonSearch')}
              value={searchPath}
              onChange={(e) => setSearchPath(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape') setSearchPath('');
              }}
              title={search.error ? t('right.regexError', { error: search.error }) : undefined}
              className={`flex-1 min-w-0 bg-jb-bg border px-2 py-1 text-[11px] rounded text-jb-text font-mono focus:outline-none ${
                search.error ? 'border-jb-error focus:border-jb-error' : 'border-jb-border focus:border-jb-accent'
              }`}
            />
            <button
              onClick={() => handleCopy(jsonContent)}
              title={t('right.copyJson')}
              className="shrink-0 p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
            >
              {copied ? <Check className="w-3.5 h-3.5 text-jb-success" /> : <Copy className="w-3.5 h-3.5" />}
            </button>
          </div>

          <div className="flex items-center gap-x-2 px-3 py-1 bg-jb-panel/50 text-[10px] text-jb-muted border-b border-jb-border">
            {/* 컬럼 이름이 길면 이름을 줄인다 (버튼과 체크 박스는 그대로) */}
            <span className="flex-1 min-w-0 truncate" title={selectedCellData?.colName}>
              {t('right.target')}: <strong className="text-jb-text">{selectedCellData?.colName || t('right.targetNone')}</strong>
            </span>
            {/* 그리드와 동기화: 누를 때마다 켜고 끈다. 켜져 있으면 accent 색 (사이드바의 에디터와 동기화와 같다) */}
            <button
              title={t('right.syncGridTitle')}
              aria-label={t('right.syncGrid')}
              aria-pressed={syncGrid}
              data-testid="json-sync-grid"
              onClick={() => setEditor({ ...settings.editor, jsonSyncGrid: !syncGrid })}
              className={`shrink-0 p-0.5 rounded ${syncGrid ? 'text-jb-accent bg-jb-accent/20 hover:bg-jb-accent/30' : 'hover:text-jb-text hover:bg-jb-hover'}`}
            >
              <ArrowLeftRight className="w-3.5 h-3.5" />
            </button>
            <label className="shrink-0 flex items-center gap-1 cursor-pointer" title={t('right.wrapTitle')}>
              <input
                type="checkbox"
                checked={wrap}
                data-testid="json-wrap"
                onChange={(e) => setEditor({ ...settings.editor, jsonWrap: e.target.checked })}
              />
              <span className="whitespace-nowrap">{t('right.wrap')}</span>
            </label>
          </div>

          <div
            ref={jsonScrollRef}
            className="flex-1 overflow-auto py-3 font-mono text-[11px] text-jb-syntax-text leading-relaxed select-text"
          >
            {search.error && (
              <div className="px-3 pb-2 text-[10px] text-jb-error">{t('right.regexError', { error: search.error })}</div>
            )}
            {filtering && selectedCellData && jsonLines.length === 0 ? (
              <div className="px-3 text-jb-muted italic">{t('right.jsonNoMatch')}</div>
            ) : (
              jsonLines.map((line, i) => (
                <div
                  key={i}
                  data-hl={line.selected ? '1' : undefined}
                  data-picked={picked?.index === i && picked.key === jsonContent ? '1' : undefined}
                  // 줄을 누르면 강조하고, 동기화가 켜져 있으면 그 줄의 컬럼으로 그리드를 옮긴다 (컬럼 검색 이동과 같다). 글자를 드래그해 고른 경우는 제외
                  onClick={() => {
                    if (line.field === undefined || !selectedCellData) return;
                    if (window.getSelection()?.toString()) return;
                    setPicked({ index: i, key: jsonContent });
                    const detail = gridGotoTarget(line, selectedCellData.record, syncGrid);
                    if (detail) window.dispatchEvent(new CustomEvent<GridGotoColumnDetail>(GRID_GOTO_COLUMN_EVENT, { detail }));
                  }}
                  // 강조 순서: 누른 줄 > 선택 컬럼의 줄 > 마우스를 올린 줄
                  className={`${wrap ? 'whitespace-pre-wrap [overflow-wrap:anywhere]' : 'whitespace-pre'} px-3 border-l-2 ${line.field !== undefined ? 'cursor-pointer' : ''} ${
                    picked?.index === i && picked.key === jsonContent
                      ? 'bg-jb-accent/50 border-jb-accent'
                      : line.selected
                        ? 'bg-jb-accent/25 border-jb-accent'
                        : `border-transparent ${line.field !== undefined ? 'hover:bg-jb-hover' : ''}`
                  }`}
                >
                  {renderText(line.text)}
                </div>
              ))
            )}
          </div>
        </div>
      )}

      {/* 탭 2: APPLY SQL (Diff & 실행) */}
      {activeTab === 'apply' && (
        <div className="flex-1 flex flex-col overflow-hidden bg-jb-bg">
          <div className="p-3 border-b border-jb-border bg-jb-panel space-y-2">
            <div className="flex items-center justify-between">
              <span className="font-semibold text-jb-text text-[11px]">{t('right.reverseSql')}</span>
              {applySql && (
                <button
                  onClick={() => handleCopy(applySql)}
                  className="p-1 text-jb-muted hover:text-jb-text"
                  title={t('right.copySql')}
                >
                  <Copy className="w-3.5 h-3.5" />
                </button>
              )}
            </div>

            {isProduction && (
              <div className="p-2 bg-jb-error/15 border border-jb-error/40 rounded text-jb-error text-[10px]">
                <strong>{t('right.prodWarnTitle')}</strong> {t('right.prodWarnBody')}
              </div>
            )}
          </div>

          <div className="flex-1 overflow-auto p-3 font-mono text-[11px] text-jb-grid-edited leading-relaxed select-text">
            {applyError ? (
              <div className="text-jb-error">{applyError}</div>
            ) : applySql ? (
              <pre>{applySql}</pre>
            ) : (
              <div className="text-jb-muted italic">
                {t('right.applyHint')}
              </div>
            )}
          </div>

          {applySql && (
            <div className="p-2 border-t border-jb-border bg-jb-panel">
              <button
                onClick={onExecuteApply}
                className="w-full py-1.5 text-xs font-bold bg-jb-success hover:brightness-110 text-jb-bg rounded transition shadow"
              >
                {t('right.execute')}
              </button>
            </div>
          )}
        </div>
      )}
    </aside>
  );
};
