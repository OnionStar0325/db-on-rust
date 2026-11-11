import React, { useState } from 'react';
import {
  Table2,
  Terminal,
  Check,
  RotateCcw,
  Plus,
  Trash2,
  Filter,
  Download
} from 'lucide-react';
import { QueryResult, DataValue, ConsoleEntry, RecordField } from '../types';
import { ResultGrid } from './ResultGrid';
import { useI18n } from '../i18n';

interface BottomPanelProps {
  data: QueryResult | null;
  onCellChange: (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => void;
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  onSelectCell: (colName: string, value: DataValue, record: RecordField[]) => void;
  onApplyClick: () => void;
  tableName?: string;
  consoleLog: ConsoleEntry[];
  onClearConsole: () => void;
  /** 단일 테이블 SELECT 결과라서 행 추가/삭제/적용이 가능한지 */
  editable: boolean;
  hasMore: boolean;
  fetching: boolean;
  fetchSize: number;
  onFetchMore: () => void;
  onFetchAll: () => void;
  primaryKeys: string[];
  /** 편집 불가 사유 (편집 가능하면 null) */
  notice: string | null;
  /** 적용 대기 중인 변경 수 (셀 수정 + 추가 + 삭제) */
  pendingCount: number;
  newRows: DataValue[][];
  deletedRows: Set<number>;
  onNewRowChange: (newRowIndex: number, colIndex: number, value: DataValue) => void;
  onAddRow: () => void;
  onDeleteRow: (row: number | null) => void;
  onRevert: () => void;
}

// props 가 바뀌지 않으면 다시 그리지 않는다 (에디터 입력, 우측 패널 갱신 등 App 리렌더와 분리).
// 상위는 콜백/배열을 고정 참조로 넘겨야 효과가 있다.
export const BottomPanel = React.memo(function BottomPanel({
  data,
  onCellChange,
  dirtyCells,
  onSelectCell,
  onApplyClick,
  tableName = 'users',
  consoleLog,
  onClearConsole,
  editable,
  hasMore,
  fetching,
  fetchSize,
  onFetchMore,
  onFetchAll,
  primaryKeys,
  notice,
  pendingCount,
  newRows,
  deletedRows,
  onNewRowChange,
  onAddRow,
  onDeleteRow,
  onRevert,
}: BottomPanelProps) {
  const { t } = useI18n();
  const [activeTab, setActiveTab] = useState<'result' | 'console'>('result');
  const [filterText, setFilterText] = useState<string>('');

  const dirtyCount = pendingCount;
  const [activeRow, setActiveRow] = useState<number | null>(null);

  return (
    <div className="h-full bg-jb-bg border-t border-jb-border flex flex-col select-none text-xs">
      {/* 1. DataGrip 탭 헤더 */}
      <div className="h-8 bg-jb-header border-b border-jb-border flex items-center justify-between px-2">
        <div className="flex items-center space-x-1 h-full">
          <button
            onClick={() => setActiveTab('result')}
            className={`flex items-center space-x-1.5 px-3 h-full font-medium text-xs border-r border-jb-border transition ${
              activeTab === 'result' ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <Table2 className="w-3.5 h-3.5" />
            <span>{t('bottom.result', { table: tableName })}</span>
            {data && <span className="text-[10px] text-jb-muted font-mono">({data.total_rows}{hasMore ? '+' : ''})</span>}
          </button>

          <button
            onClick={() => setActiveTab('console')}
            className={`flex items-center space-x-1.5 px-3 h-full font-medium text-xs border-r border-jb-border transition ${
              activeTab === 'console' ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text'
            }`}
          >
            <Terminal className="w-3.5 h-3.5" />
            <span>{t('bottom.console')}</span>
          </button>
        </div>

        {/* 우측 결과 통계 */}
        {data && (
          <div className="flex items-center space-x-3 text-[11px] text-jb-muted font-mono">
            <span>{t('bottom.rows')}: <strong className="text-jb-text">{data.total_rows}{hasMore ? '+' : ''}</strong></span>
            <span>|</span>
            <span>{t('bottom.time')}: <strong className="text-jb-success">{data.execution_time_ms}ms</strong></span>
          </div>
        )}
      </div>

      {/* 2. DataGrip 액션 툴바 */}
      <div className="h-7 bg-jb-panel border-b border-jb-border flex items-center justify-between px-2 text-[11px]">
        <div className="flex items-center space-x-1">
          <button
            title={editable ? t('bottom.addRow') : t('app.notEditable')}
            onClick={onAddRow}
            disabled={!editable}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
          <button
            title={editable ? t('bottom.deleteRow') : t('app.notEditable')}
            onClick={() => onDeleteRow(activeRow)}
            disabled={!editable || activeRow === null}
            className="p-1 text-jb-muted hover:text-jb-error hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
          <button
            title={t('bottom.revert')}
            onClick={onRevert}
            disabled={pendingCount === 0}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <RotateCcw className="w-3.5 h-3.5" />
          </button>

          <div className="h-3 w-px bg-jb-border mx-1" />

          {/* Apply 버튼 */}
          <button
            onClick={onApplyClick}
            disabled={dirtyCount === 0}
            className={`flex items-center space-x-1 px-2.5 py-0.5 rounded text-[11px] font-bold transition ${
              dirtyCount > 0
                ? 'bg-jb-warn hover:brightness-110 text-slate-950 shadow'
                : 'text-jb-muted opacity-40 cursor-not-allowed'
            }`}
          >
            <Check className="w-3.5 h-3.5" />
            <span>{t('bottom.apply', { n: dirtyCount })}</span>
          </button>
        </div>

        {/* 필터 및 Export */}
        <div className="flex items-center space-x-2">
          <div className="flex items-center space-x-1 bg-jb-bg border border-jb-border rounded px-1.5 py-0.5">
            <Filter className="w-3 h-3 text-jb-muted" />
            <input
              type="text"
              placeholder={t('bottom.filterPlaceholder')}
              value={filterText}
              onChange={(e) => setFilterText(e.target.value)}
              className="bg-transparent text-[10px] text-jb-text font-mono focus:outline-none w-36"
            />
          </div>
          <button title={t('bottom.export')} className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded">
            <Download className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      {/* 3. 테이블 그리드 또는 콘솔 본문 */}
      {activeTab === 'result' ? (
        <div className="flex-1 min-h-0 bg-jb-bg">
          <ResultGrid
            data={data}
            dirtyCells={dirtyCells}
            onCellChange={onCellChange}
            onSelectCell={onSelectCell}
            filterText={filterText}
            newRows={newRows}
            deletedRows={deletedRows}
            onNewRowChange={onNewRowChange}
            onActiveRowChange={setActiveRow}
            editable={editable}
            hasMore={hasMore}
            fetching={fetching}
            fetchSize={fetchSize}
            onFetchMore={onFetchMore}
            onFetchAll={onFetchAll}
            primaryKeys={primaryKeys}
            notice={notice}
          />
        </div>
      ) : (
        <div className="flex-1 overflow-auto p-3 font-mono text-[11px] text-jb-text bg-jb-bg leading-relaxed select-text">
          <div className="text-jb-muted">{t('bottom.consoleHeader')}</div>
          <div className="text-jb-success">{t('bottom.consoleConnected')}</div>
          {consoleLog.length > 0 && (
            <button onClick={onClearConsole} className="float-right text-[10px] text-jb-muted hover:text-jb-text">
              {t('console.clear')}
            </button>
          )}
          {consoleLog.map((e) => (
            <div key={e.id} className="mt-2">
              <div className={e.kind === 'error' ? 'text-jb-error' : e.kind === 'apply' ? 'text-jb-warn' : 'text-jb-muted'}>
                [{e.time}]{' '}
                {e.kind === 'query' && t('console.query', { ms: e.ms ?? 0, rows: e.rows ?? 0 })}
                {e.kind === 'apply' && t('console.apply', { n: e.affected ?? 0 })}
                {e.kind === 'error' && t('console.error', { error: e.error ?? '' })}
                {e.kind === 'fetch' && t('console.fetch', { n: e.rows ?? 0, total: e.total ?? 0 })}
              </div>
              {e.sql && <pre className="whitespace-pre-wrap text-jb-text">{e.sql}</pre>}
            </div>
          ))}
          {dirtyCount > 0 && (
            <div className="text-jb-warn mt-1">
              {t('bottom.consoleGrid', { n: dirtyCount })}
            </div>
          )}
        </div>
      )}
    </div>
  );
});
