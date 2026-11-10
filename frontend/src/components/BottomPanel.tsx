import React, { useState } from 'react';
import {
  Table2,
  Terminal,
  Check,
  RotateCcw,
  Plus,
  Trash2,
  Filter,
  Download,
  AlertCircle
} from 'lucide-react';
import { QueryResult, DataValue } from '../types';
import { useI18n } from '../i18n';

interface BottomPanelProps {
  data: QueryResult | null;
  onCellChange: (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => void;
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  onSelectCell: (colName: string, value: DataValue) => void;
  onApplyClick: () => void;
  tableName?: string;
}

export const BottomPanel: React.FC<BottomPanelProps> = ({
  data,
  onCellChange,
  dirtyCells,
  onSelectCell,
  onApplyClick,
  tableName = 'users',
}) => {
  const { t } = useI18n();
  const [activeTab, setActiveTab] = useState<'result' | 'console'>('result');
  const [editingCell, setEditingCell] = useState<{ row: number; col: number } | null>(null);
  const [editValue, setEditValue] = useState<string>('');
  const [filterText, setFilterText] = useState<string>('');

  const dirtyCount = Object.keys(dirtyCells).length;

  const startEditing = (rowIdx: number, colIdx: number, currentVal: DataValue) => {
    setEditingCell({ row: rowIdx, col: colIdx });
    setEditValue(currentVal.value !== undefined && currentVal.value !== null ? String(currentVal.value) : '');
  };

  const saveEdit = (rowIdx: number, colIdx: number) => {
    if (!editingCell || !data) return;
    const col = data.columns[colIdx];
    const original = data.rows[rowIdx].values[colIdx];

    let typedNewVal: DataValue;
    if (editValue.trim() === '') {
      typedNewVal = { type: 'Null' };
    } else if (!isNaN(Number(editValue))) {
      typedNewVal = { type: 'Int', value: Number(editValue) };
    } else {
      typedNewVal = { type: 'Text', value: editValue };
    }

    onCellChange(rowIdx, col.name, original, typedNewVal);
    setEditingCell(null);
  };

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
            {data && <span className="text-[10px] text-jb-muted font-mono">({data.total_rows})</span>}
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
            <span>{t('bottom.rows')}: <strong className="text-jb-text">{data.total_rows}</strong></span>
            <span>|</span>
            <span>{t('bottom.time')}: <strong className="text-jb-success">{data.execution_time_ms}ms</strong></span>
          </div>
        )}
      </div>

      {/* 2. DataGrip 액션 툴바 */}
      <div className="h-7 bg-jb-panel border-b border-jb-border flex items-center justify-between px-2 text-[11px]">
        <div className="flex items-center space-x-1">
          <button title={t('bottom.addRow')} className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded">
            <Plus className="w-3.5 h-3.5" />
          </button>
          <button title={t('bottom.deleteRow')} className="p-1 text-jb-muted hover:text-jb-error hover:bg-jb-hover rounded">
            <Trash2 className="w-3.5 h-3.5" />
          </button>
          <button title={t('bottom.revert')} className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded">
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
        <div className="flex-1 overflow-auto bg-jb-bg">
          {!data || !data.columns || data.columns.length === 0 ? (
            <div className="flex flex-col items-center justify-center h-full text-jb-muted text-xs">
              <AlertCircle className="w-6 h-6 mb-1.5 opacity-40" />
              <span>{t('bottom.empty')}</span>
            </div>
          ) : (
            <table className="w-full border-collapse text-[11px] font-mono text-left">
              <thead className="bg-jb-panel text-jb-muted sticky top-0 z-10 border-b border-jb-border shadow-sm">
                <tr>
                  <th className="p-1.5 border-r border-jb-border w-10 text-center bg-jb-panel text-[10px]">#</th>
                  {data.columns.map((col, idx) => (
                    <th key={idx} className="p-1.5 border-r border-jb-border min-w-[120px] max-w-[240px]">
                      <div className="flex items-center justify-between">
                        <span className={`font-semibold ${col.is_primary_key ? 'text-amber-400' : 'text-jb-text'}`}>
                          {col.name} {col.is_primary_key && '🔑'}
                        </span>
                        <span className="text-[9px] text-jb-muted font-normal">{col.raw_type_name}</span>
                      </div>
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {data.rows.map((row, rIdx) => (
                  <tr key={rIdx} className="hover:bg-jb-hover/60 border-b border-jb-border/40">
                    <td className="p-1.5 border-r border-jb-border/40 text-center text-jb-muted bg-jb-panel/30 text-[10px]">
                      {rIdx + 1}
                    </td>
                    {row.values.map((cell, cIdx) => {
                      const colName = data.columns[cIdx].name;
                      const cellKey = `${rIdx}_${colName}`;
                      const isDirty = !!dirtyCells[cellKey];
                      const currentCell = isDirty ? dirtyCells[cellKey].current : cell;
                      const isEditing = editingCell?.row === rIdx && editingCell?.col === cIdx;

                      const strVal = currentCell.value !== undefined ? String(currentCell.value) : '';

                      return (
                        <td
                          key={cIdx}
                          onClick={() => onSelectCell(colName, currentCell)}
                          onDoubleClick={() => startEditing(rIdx, cIdx, currentCell)}
                          className={`p-1.5 border-r border-jb-border/40 truncate max-w-[260px] cursor-pointer transition ${
                            isDirty ? 'bg-amber-950/40 border-amber-600/70 text-amber-300 font-semibold' : 'text-jb-text'
                          }`}
                        >
                          {isEditing ? (
                            <input
                              autoFocus
                              type="text"
                              value={editValue}
                              onChange={(e) => setEditValue(e.target.value)}
                              onBlur={() => saveEdit(rIdx, cIdx)}
                              onKeyDown={(e) => {
                                if (e.key === 'Enter') saveEdit(rIdx, cIdx);
                                if (e.key === 'Escape') setEditingCell(null);
                              }}
                              className="w-full bg-jb-panel border border-jb-accent px-1 py-0.5 rounded text-white font-mono text-[11px] focus:outline-none"
                            />
                          ) : currentCell.type === 'Null' ? (
                            <span className="text-jb-muted italic text-[10px]">null</span>
                          ) : (
                            <span className="truncate">{strVal}</span>
                          )}
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      ) : (
        <div className="flex-1 overflow-auto p-3 font-mono text-[11px] text-jb-text bg-jb-bg leading-relaxed select-text">
          <div className="text-jb-muted">{t('bottom.consoleHeader')}</div>
          <div className="text-jb-success">{t('bottom.consoleConnected')}</div>
          {data && (
            <div className="text-jb-muted mt-1">
              {t('bottom.consoleQuery', { ms: data.execution_time_ms, rows: data.total_rows })}
            </div>
          )}
          {dirtyCount > 0 && (
            <div className="text-jb-warn mt-1">
              {t('bottom.consoleGrid', { n: dirtyCount })}
            </div>
          )}
        </div>
      )}
    </div>
  );
};
