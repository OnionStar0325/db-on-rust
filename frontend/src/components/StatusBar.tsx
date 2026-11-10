import React from 'react';
import { Database, ShieldCheck, Clock, Layers } from 'lucide-react';
import { ConnectionProfile, QueryResult } from '../types';

interface StatusBarProps {
  currentConnection: ConnectionProfile | null;
  queryResult: QueryResult | null;
  dirtyCount: number;
}

export const StatusBar: React.FC<StatusBarProps> = ({
  currentConnection,
  queryResult,
  dirtyCount,
}) => {
  const primaryColor = currentConnection?.environment.primary_color || '#3574f0';
  const envLevel = typeof currentConnection?.environment.level === 'string'
    ? currentConnection.environment.level.toUpperCase()
    : 'CUSTOM';

  return (
    <footer className="h-6 bg-jb-panel border-t border-jb-border flex items-center justify-between px-3 text-[11px] text-jb-muted select-none font-mono shrink-0">
      {/* 좌측: 현재 세션 & 환경 정보 */}
      <div className="flex items-center space-x-3">
        <div className="flex items-center space-x-1.5 text-jb-text font-semibold">
          <Database className="w-3.5 h-3.5 text-jb-accent" />
          <span>{currentConnection?.name || 'No Connection'}</span>
        </div>

        {currentConnection && (
          <div className="flex items-center space-x-1">
            <span
              className="w-1.5 h-1.5 rounded-full inline-block"
              style={{ backgroundColor: primaryColor }}
            />
            <span style={{ color: primaryColor }} className="font-bold text-[10px]">
              {envLevel}
            </span>
          </div>
        )}

        <div className="flex items-center space-x-1 text-jb-muted">
          <ShieldCheck className="w-3 h-3 text-jb-success" />
          <span>{currentConnection?.read_only ? 'READ-ONLY' : 'READ-WRITE'}</span>
        </div>
      </div>

      {/* 우측: 쿼리 통계, 인코딩, 버퍼 상태 */}
      <div className="flex items-center space-x-3">
        {dirtyCount > 0 && (
          <span className="text-jb-warn font-semibold">
            {dirtyCount} pending change(s)
          </span>
        )}

        {queryResult && (
          <div className="flex items-center space-x-1 text-jb-text">
            <Clock className="w-3 h-3 text-jb-muted" />
            <span>{queryResult.execution_time_ms} ms</span>
            <span>({queryResult.total_rows} rows)</span>
          </div>
        )}

        <div className="flex items-center space-x-1 text-jb-muted">
          <Layers className="w-3 h-3" />
          <span>UTF-8</span>
          <span>·</span>
          <span>CRLF</span>
        </div>
      </div>
    </footer>
  );
};
