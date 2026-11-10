import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Code,
  FileCode,
  CheckCircle2,
  Copy,
  Check,
  ChevronRight,
  ChevronLeft,
  Search,
  Sparkles
} from 'lucide-react';
import { DataValue, SelectedCell } from '../types';
import { makeMatcher, recordToJsonLines } from '../utils/recordJson';
import { useI18n } from '../i18n';

interface RightPanelProps {
  isOpen: boolean;
  onToggle: () => void;
  selectedCellData: SelectedCell | null;
  applySql: string | null;
  applyError: string | null;
  onExecuteApply: () => void;
  isProduction?: boolean;
}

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
  const [activeTab, setActiveTab] = useState<'json' | 'script' | 'apply'>('json');
  const [copied, setCopied] = useState<boolean>(false);
  const [searchPath, setSearchPath] = useState<string>('');
  const jsonScrollRef = useRef<HTMLDivElement>(null);
  const search = useMemo(() => makeMatcher(searchPath), [searchPath]);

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
  const jsonLines = selectedCellData
    ? recordToJsonLines(selectedCellData.record, selectedCellData.colName, search.matcher)
    : [{ text: JSON.stringify({ message: t('right.noCell') }, null, 2), selected: false }];
  const jsonContent = jsonLines.map((l) => l.text).join('\n');

  // 일치한 부분을 <mark> 로 강조
  const renderText = (text: string): React.ReactNode => {
    const hl = search.matcher?.highlight;
    if (!hl || !text) return text || ' ';
    const parts: React.ReactNode[] = [];
    let last = 0;
    for (const m of text.matchAll(hl)) {
      if (!m[0]) continue;
      const idx = m.index ?? 0;
      if (idx > last) parts.push(text.slice(last, idx));
      parts.push(
        <mark key={idx} className="bg-amber-400/40 text-white rounded-sm">
          {m[0]}
        </mark>,
      );
      last = idx + m[0].length;
    }
    if (last < text.length) parts.push(text.slice(last));
    return parts.length > 0 ? parts : text;
  };

  const handleCopy = (text: string) => {
    navigator.clipboard.writeText(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  const sampleDdlScript = `-- DataGrip Style Reverse Generated DDL / Script
CREATE TABLE public.users (
  id INT NOT NULL,
  name VARCHAR(100) NOT NULL,
  email VARCHAR(255),
  extra_info JSONB,
  status VARCHAR(20) NOT NULL,
  CONSTRAINT pk_users PRIMARY KEY (id)
);

-- Row Data Snapshot
INSERT INTO public.users (id, name, email, extra_info, status)
VALUES (101, '홍길동', 'hong@example.com', '{"theme":"dark","roles":["admin"]}', 'ACTIVE');`;

  return (
    <aside className="w-full bg-jb-panel border-l border-jb-border flex flex-col h-full select-none text-xs">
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
            onClick={() => setActiveTab('script')}
            className={`flex items-center space-x-1 px-2.5 py-1.5 text-xs rounded transition ${
              activeTab === 'script' ? 'bg-jb-bg text-jb-accent font-semibold shadow-sm' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <FileCode className="w-3.5 h-3.5" />
            <span>{t('right.tabScript')}</span>
          </button>

          <button
            onClick={() => setActiveTab('apply')}
            className={`flex items-center space-x-1 px-2.5 py-1.5 text-xs rounded relative transition ${
              activeTab === 'apply' ? 'bg-jb-bg text-jb-warn font-semibold shadow-sm' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <CheckCircle2 className="w-3.5 h-3.5" />
            <span>{t('right.tabApply')}</span>
            {applySql && <span className="w-1.5 h-1.5 rounded-full bg-amber-400 absolute top-1 right-1"></span>}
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
              type="text"
              placeholder={t('right.jsonSearch')}
              value={searchPath}
              onChange={(e) => setSearchPath(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape') setSearchPath('');
              }}
              title={search.error ? t('right.regexError', { error: search.error }) : undefined}
              className={`flex-1 bg-jb-bg border px-2 py-1 text-[11px] rounded text-jb-text font-mono focus:outline-none ${
                search.error ? 'border-red-500 focus:border-red-500' : 'border-jb-border focus:border-jb-accent'
              }`}
            />
            <button
              onClick={() => handleCopy(jsonContent)}
              title={t('right.copyJson')}
              className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
            >
              {copied ? <Check className="w-3.5 h-3.5 text-jb-success" /> : <Copy className="w-3.5 h-3.5" />}
            </button>
          </div>

          <div className="flex items-center justify-between px-3 py-1 bg-jb-panel/50 text-[10px] text-jb-muted border-b border-jb-border">
            <span>{t('right.target')}: <strong className="text-jb-text">{selectedCellData?.colName || t('right.targetNone')}</strong></span>
            <span className="flex items-center space-x-1 text-jb-accent">
              <Sparkles className="w-3 h-3" />
              <span>{t('right.autoFormatted')}</span>
            </span>
          </div>

          <div
            ref={jsonScrollRef}
            className="flex-1 overflow-auto py-3 font-mono text-[11px] text-emerald-400 leading-relaxed select-text"
          >
            {search.error && (
              <div className="px-3 pb-2 text-[10px] text-red-400">{t('right.regexError', { error: search.error })}</div>
            )}
            {filtering && jsonLines.length === 0 ? (
              <div className="px-3 text-jb-muted italic">{t('right.jsonNoMatch')}</div>
            ) : (
              jsonLines.map((line, i) => (
                <div
                  key={i}
                  data-hl={line.selected ? '1' : undefined}
                  className={`whitespace-pre px-3 ${line.selected ? 'bg-jb-accent/25 border-l-2 border-jb-accent text-white' : 'border-l-2 border-transparent'}`}
                >
                  {renderText(line.text)}
                </div>
              ))
            )}
          </div>
        </div>
      )}

      {/* 탭 2: SCRIPT / DDL */}
      {activeTab === 'script' && (
        <div className="flex-1 flex flex-col overflow-hidden bg-jb-bg">
          <div className="flex items-center justify-between px-3 py-1.5 border-b border-jb-border bg-jb-panel text-[11px] text-jb-muted">
            <span>{t('right.scriptSnapshot')}</span>
            <button
              onClick={() => handleCopy(sampleDdlScript)}
              className="flex items-center space-x-1 text-jb-accent hover:underline"
            >
              <Copy className="w-3 h-3" />
              <span>{t('right.copyScript')}</span>
            </button>
          </div>
          <div className="flex-1 overflow-auto p-3 font-mono text-[11px] text-blue-300 leading-relaxed select-text">
            <pre>{sampleDdlScript}</pre>
          </div>
        </div>
      )}

      {/* 탭 3: APPLY SQL (Diff & 실행) */}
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

          <div className="flex-1 overflow-auto p-3 font-mono text-[11px] text-amber-300 leading-relaxed select-text">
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
                className="w-full py-1.5 text-xs font-bold bg-jb-success hover:brightness-110 text-white rounded transition shadow"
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
