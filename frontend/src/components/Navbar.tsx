import React from 'react';
import { Play, AlignLeft, Layers, Variable, Database } from 'lucide-react';
import { ConnectionProfile } from '../types';

interface NavbarProps {
  connections: ConnectionProfile[];
  currentConnection: ConnectionProfile | null;
  onSelectConnection: (conn: ConnectionProfile) => void;
  onRunQuery: () => void;
  onOpenMultiDbModal: () => void;
  onFormatQuery: () => void;
  onCheckVariables: () => void;
  isRunning: boolean;
}

export const Navbar: React.FC<NavbarProps> = ({
  connections,
  currentConnection,
  onSelectConnection,
  onRunQuery,
  onOpenMultiDbModal,
  onFormatQuery,
  onCheckVariables,
  isRunning,
}) => {
  const envLevel = typeof currentConnection?.environment.level === 'string'
    ? currentConnection.environment.level.toUpperCase()
    : 'CUSTOM';

  const primaryColor = currentConnection?.environment.primary_color || '#3b82f6';

  return (
    <header className="h-12 bg-slate-850 border-b border-slate-700 flex items-center justify-between px-3 shrink-0">
      {/* 좌측: 로고 및 커넥션 선택, 환경 뱃지 */}
      <div className="flex items-center space-x-3">
        <div className="flex items-center space-x-2 pr-2 border-r border-slate-700">
          <Database className="w-5 h-5 text-blue-400" />
          <span className="font-bold text-sm tracking-tight text-white hidden sm:inline">db-on-rust</span>
        </div>

        {/* 커넥션 선택 드롭다운 */}
        <div className="flex items-center space-x-2">
          <select
            value={currentConnection?.id || ''}
            onChange={(e) => {
              const selected = connections.find((c) => c.id === e.target.value);
              if (selected) onSelectConnection(selected);
            }}
            className="bg-slate-900 border border-slate-700 text-xs text-slate-200 rounded px-2.5 py-1 focus:outline-none focus:border-blue-500 font-mono"
          >
            {connections.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>

          {/* 환경 색상 뱃지 */}
          {currentConnection && (
            <span
              className="px-2.5 py-0.5 text-[11px] font-bold rounded-full border shadow-sm transition"
              style={{
                backgroundColor: `${primaryColor}25`,
                color: primaryColor,
                borderColor: `${primaryColor}60`,
              }}
            >
              ● {envLevel}
            </span>
          )}
        </div>
      </div>

      {/* 우측: 툴바 액션 버튼들 */}
      <div className="flex items-center space-x-2">
        <button
          onClick={onFormatQuery}
          title="SQL 포맷팅 (Shift+Alt+F)"
          className="flex items-center space-x-1 px-2.5 py-1 text-xs bg-slate-800 hover:bg-slate-700 border border-slate-700 rounded text-slate-300 transition"
        >
          <AlignLeft className="w-3.5 h-3.5" />
          <span className="hidden md:inline">포맷팅</span>
        </button>

        <button
          onClick={onCheckVariables}
          title="SQL 내 변수 바인딩 검출"
          className="flex items-center space-x-1 px-2.5 py-1 text-xs bg-slate-800 hover:bg-slate-700 border border-slate-700 rounded text-amber-300 transition"
        >
          <Variable className="w-3.5 h-3.5" />
          <span className="hidden md:inline">변수 바인딩</span>
        </button>

        <button
          onClick={onOpenMultiDbModal}
          title="여러 데이터베이스에 동시 쿼리 실행"
          className="flex items-center space-x-1 px-2.5 py-1 text-xs bg-purple-900/60 hover:bg-purple-800 border border-purple-700 rounded text-purple-200 transition"
        >
          <Layers className="w-3.5 h-3.5" />
          <span>멀티 DB 동시실행</span>
        </button>

        <button
          onClick={onRunQuery}
          disabled={isRunning}
          style={{ backgroundColor: primaryColor }}
          className="flex items-center space-x-1.5 px-3.5 py-1 text-xs rounded text-white font-bold shadow-md hover:brightness-110 active:scale-95 transition disabled:opacity-50"
        >
          <Play className="w-3.5 h-3.5 fill-current" />
          <span>{isRunning ? '실행 중...' : '실행 (Ctrl+Enter)'}</span>
        </button>
      </div>
    </header>
  );
};
