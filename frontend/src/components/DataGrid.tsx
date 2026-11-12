import React, { useState } from 'react';
import { QueryResult, DataValue } from '../types';
import { Code2, Check, AlertCircle } from 'lucide-react';

interface DataGridProps {
  data: QueryResult | null;
  onCellChange: (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => void;
  dirtyCells: Record<string, { original: DataValue; current: DataValue }>;
  onOpenJsonView: (jsonContent: any, colName: string) => void;
  onApplyClick: () => void;
  tableName?: string;
}

export const DataGrid: React.FC<DataGridProps> = ({
  data,
  onCellChange,
  dirtyCells,
  onOpenJsonView,
  onApplyClick,
  tableName = 'users',
}) => {
  const [editingCell, setEditingCell] = useState<{ row: number; col: number } | null>(null);
  const [editValue, setEditValue] = useState<string>('');

  if (!data || !data.columns || data.columns.length === 0) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center text-slate-500 text-xs">
        <AlertCircle className="w-8 h-8 mb-2 opacity-50 text-slate-400" />
        <span>실행된 쿼리 결과가 없거나 반환된 행이 없습니다.</span>
      </div>
    );
  }

  const startEditing = (rowIdx: number, colIdx: number, currentVal: DataValue) => {
    setEditingCell({ row: rowIdx, col: colIdx });
    setEditValue(currentVal.value !== undefined && currentVal.value !== null ? String(currentVal.value) : '');
  };

  const saveEdit = (rowIdx: number, colIdx: number) => {
    if (!editingCell) return;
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

  const dirtyCount = Object.keys(dirtyCells).length;

  return (
    <div className="flex-1 flex flex-col h-full bg-slate-900 overflow-hidden select-none">
      {/* 데이터 그리드 컨트롤 바 */}
      <div className="flex items-center justify-between px-3 py-1.5 bg-slate-850 border-b border-slate-700 text-xs">
        <div className="flex items-center space-x-3 text-slate-400">
          <span>테이블: <strong className="text-slate-200 font-mono">{tableName}</strong></span>
          <span>|</span>
          <span>총 행수: <strong className="text-blue-400 font-mono">{data.total_rows}</strong></span>
          <span>|</span>
          <span>실행시간: <strong className="text-emerald-400 font-mono">{data.execution_time_ms}ms</strong></span>
          <span>|</span>
          <span>DB: <strong className="text-sky-400 font-mono">{data.db_time_ms ?? data.execution_time_ms}ms</strong></span>
        </div>

        {dirtyCount > 0 && (
          <div className="flex items-center space-x-2">
            <span className="text-amber-400 text-xs font-semibold">
              수정된 셀 {dirtyCount}개
            </span>
            <button
              onClick={onApplyClick}
              className="flex items-center space-x-1 px-3 py-1 bg-amber-600 hover:bg-amber-500 rounded text-slate-950 font-bold text-xs shadow-md transition"
            >
              <Check className="w-3.5 h-3.5" />
              <span>변경사항 적용 (Apply)</span>
            </button>
          </div>
        )}
      </div>

      {/* 테이블 그리드 영역 */}
      <div className="flex-1 overflow-auto">
        <table className="w-full border-collapse text-xs font-mono text-left">
          <thead className="bg-slate-800 text-slate-300 sticky top-0 z-10 shadow">
            <tr>
              <th className="p-2 border-b border-r border-slate-700 w-12 text-center text-slate-500 bg-slate-800">#</th>
              {data.columns.map((col, idx) => (
                <th key={idx} className="p-2 border-b border-r border-slate-700 min-w-[120px] max-w-[240px]">
                  <div className="flex items-center justify-between">
                    <span className={`font-semibold ${col.is_primary_key ? 'text-amber-400' : 'text-slate-200'}`}>
                      {col.name} {col.is_primary_key && '🔑'}
                    </span>
                    <span className="text-[10px] text-slate-500 font-normal">{col.raw_type_name}</span>
                  </div>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {data.rows.map((row, rIdx) => (
              <tr key={rIdx} className="hover:bg-slate-800/60 border-b border-slate-800">
                <td className="p-2 border-r border-slate-800 text-center text-slate-500 bg-slate-850/50">
                  {rIdx + 1}
                </td>
                {row.values.map((cell, cIdx) => {
                  const colName = data.columns[cIdx].name;
                  const cellKey = `${rIdx}_${colName}`;
                  const isDirty = !!dirtyCells[cellKey];
                  const currentCell = isDirty ? dirtyCells[cellKey].current : cell;

                  const isEditing = editingCell?.row === rIdx && editingCell?.col === cIdx;

                  // JSON 감지
                  const strVal = currentCell.value !== undefined ? String(currentCell.value) : '';
                  const isJson = currentCell.type === 'Json' || (strVal.startsWith('{') && strVal.endsWith('}'));

                  return (
                    <td
                      key={cIdx}
                      onDoubleClick={() => startEditing(rIdx, cIdx, currentCell)}
                      className={`p-2 border-r border-slate-800 truncate max-w-[260px] relative transition ${
                        isDirty ? 'bg-amber-950/40 border-amber-600/60 text-amber-200' : 'text-slate-200'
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
                          className="w-full bg-slate-950 border border-blue-500 px-1 py-0.5 rounded text-white font-mono text-xs focus:outline-none"
                        />
                      ) : (
                        <div className="flex items-center justify-between group">
                          <span className="truncate">
                            {currentCell.type === 'Null' ? (
                              <span className="text-slate-600 italic">NULL</span>
                            ) : (
                              strVal
                            )}
                          </span>

                          {isJson && (
                            <button
                              onClick={(e) => {
                                e.stopPropagation();
                                onOpenJsonView(currentCell.value, colName);
                              }}
                              title="JSON 뷰어로 열기"
                              className="ml-1.5 p-1 text-blue-400 hover:text-blue-200 bg-blue-950/60 hover:bg-blue-900 rounded shrink-0 opacity-80 group-hover:opacity-100 transition"
                            >
                              <Code2 className="w-3 h-3" />
                            </button>
                          )}
                        </div>
                      )}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
};
