import React, { useState } from 'react';
import {
  Database,
  ChevronRight,
  ChevronDown,
  Table2,
  Key,
  Folder,
  RefreshCw,
  Plus,
  Server,
  Pencil
} from 'lucide-react';
import { ConnectionProfile } from '../types';
import { useI18n } from '../i18n';

interface SidebarProps {
  connections: ConnectionProfile[];
  currentConnection: ConnectionProfile | null;
  onSelectConnection: (conn: ConnectionProfile) => void;
  onTableDoubleClick: (tableName: string) => void;
  onAddConnection: () => void;
  onEditConnection: (conn: ConnectionProfile) => void;
}

export const Sidebar: React.FC<SidebarProps> = ({
  connections,
  currentConnection,
  onSelectConnection,
  onTableDoubleClick,
  onAddConnection,
  onEditConnection,
}) => {
  const { t } = useI18n();
  const [expandedNodes, setExpandedNodes] = useState<Record<string, boolean>>({
    'schemas': true,
    'tables': true,
  });

  const toggleNode = (nodeId: string) => {
    setExpandedNodes((prev) => ({ ...prev, [nodeId]: !prev[nodeId] }));
  };

  const sampleTables = [
    {
      name: 'users',
      columns: [
        { name: 'id', type: 'INT', isPk: true },
        { name: 'name', type: 'VARCHAR(100)', isPk: false },
        { name: 'email', type: 'VARCHAR(255)', isPk: false },
        { name: 'extra_info', type: 'JSONB', isPk: false },
        { name: 'status', type: 'VARCHAR(20)', isPk: false },
      ],
    },
    {
      name: 'orders',
      columns: [
        { name: 'order_id', type: 'BIGINT', isPk: true },
        { name: 'user_id', type: 'INT', isPk: false },
        { name: 'order_payload', type: 'JSON', isPk: false },
        { name: 'amount', type: 'DECIMAL(10,2)', isPk: false },
      ],
    },
    {
      name: 'products',
      columns: [
        { name: 'product_id', type: 'INT', isPk: true },
        { name: 'title', type: 'VARCHAR(200)', isPk: false },
        { name: 'spec_json', type: 'JSON', isPk: false },
      ],
    },
  ];

  return (
    <aside className="w-full bg-jb-panel border-r border-jb-border flex flex-col h-full select-none text-xs">
      {/* 사이드바 헤더 (Database Explorer) */}
      <div className="h-9 px-3 flex items-center justify-between border-b border-jb-border bg-jb-header font-medium text-jb-text">
        <div className="flex items-center space-x-1.5">
          <Database className="w-4 h-4 text-jb-accent" />
          <span className="font-semibold tracking-tight text-xs">{t('sidebar.title')}</span>
        </div>
        <div className="flex items-center space-x-1 text-jb-muted">
          <button title={t('sidebar.addDataSource')} onClick={onAddConnection} className="p-1 hover:text-jb-text hover:bg-jb-hover rounded">
            <Plus className="w-3.5 h-3.5" />
          </button>
          <button title={t('sidebar.refresh')} className="p-1 hover:text-jb-text hover:bg-jb-hover rounded">
            <RefreshCw className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      {/* 접속 목록 셀렉터 */}
      <div className="p-2 border-b border-jb-border bg-jb-panel">
        <label className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider block mb-1">
          {t('sidebar.activeDataSource')}
        </label>
        <div className="flex items-center space-x-1">
        <select
          value={currentConnection?.id || ''}
          onChange={(e) => {
            const found = connections.find((c) => c.id === e.target.value);
            if (found) onSelectConnection(found);
          }}
          className="flex-1 min-w-0 bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono truncate"
        >
          {connections.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}
            </option>
          ))}
        </select>
          <button
            title={t('sidebar.editDataSource')}
            disabled={!currentConnection}
            onClick={() => currentConnection && onEditConnection(currentConnection)}
            className="p-1.5 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-40"
          >
            <Pencil className="w-3.5 h-3.5" />
          </button>
        </div>

        {currentConnection && (
          <div className="mt-1.5 flex items-center justify-between text-[11px] text-jb-muted">
            <span className="flex items-center space-x-1.5 truncate">
              <span
                className="w-2 h-2 rounded-full inline-block"
                style={{ backgroundColor: currentConnection.environment.primary_color }}
              />
              <span className="truncate">{currentConnection.connection_url}</span>
            </span>
            <span
              className="text-[10px] font-bold px-1.5 py-0.2 rounded"
              style={{
                backgroundColor: `${currentConnection.environment.primary_color}22`,
                color: currentConnection.environment.primary_color,
              }}
            >
              {typeof currentConnection.environment.level === 'string'
                ? currentConnection.environment.level.toUpperCase()
                : 'CUSTOM'}
            </span>
          </div>
        )}
      </div>

      {/* 데이터베이스 객체 트리 (DataGrip 스타일 트리) */}
      <div className="flex-1 overflow-y-auto p-1.5 space-y-0.5 font-mono text-[11px] text-jb-text">
        {/* 루트: 현재 데이터베이스 노드 */}
        <div>
          <div
            onClick={() => toggleNode('db-root')}
            className="flex items-center space-x-1 px-1.5 py-1 hover:bg-jb-hover rounded cursor-pointer text-jb-text font-semibold"
          >
            {expandedNodes['db-root'] !== false ? (
              <ChevronDown className="w-3.5 h-3.5 text-jb-muted" />
            ) : (
              <ChevronRight className="w-3.5 h-3.5 text-jb-muted" />
            )}
            <Server className="w-3.5 h-3.5 text-jb-accent" />
            <span>{currentConnection?.name || 'Local Database'}</span>
          </div>

          {expandedNodes['db-root'] !== false && (
            <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
              {/* 스키마 노드 */}
              <div>
                <div
                  onClick={() => toggleNode('schemas')}
                  className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
                >
                  {expandedNodes['schemas'] ? (
                    <ChevronDown className="w-3 h-3" />
                  ) : (
                    <ChevronRight className="w-3 h-3" />
                  )}
                  <Folder className="w-3.5 h-3.5 text-amber-500/80" />
                  <span className="font-medium text-jb-text">public (schema)</span>
                </div>

                {expandedNodes['schemas'] && (
                  <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                    {/* 테이블 노드 */}
                    <div>
                      <div
                        onClick={() => toggleNode('tables')}
                        className="flex items-center space-x-1 px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer text-jb-muted hover:text-jb-text"
                      >
                        {expandedNodes['tables'] ? (
                          <ChevronDown className="w-3 h-3" />
                        ) : (
                          <ChevronRight className="w-3 h-3" />
                        )}
                        <Folder className="w-3.5 h-3.5 text-blue-400/80" />
                        <span>tables ({sampleTables.length})</span>
                      </div>

                      {expandedNodes['tables'] && (
                        <div className="ml-3 pl-1 border-l border-jb-border/60 space-y-0.5 mt-0.5">
                          {sampleTables.map((tbl) => (
                            <div key={tbl.name}>
                              <div
                                onClick={() => toggleNode(`tbl-${tbl.name}`)}
                                onDoubleClick={() => onTableDoubleClick(tbl.name)}
                                className="flex items-center justify-between px-1.5 py-0.5 hover:bg-jb-hover rounded cursor-pointer group"
                              >
                                <div className="flex items-center space-x-1.5 truncate">
                                  {expandedNodes[`tbl-${tbl.name}`] ? (
                                    <ChevronDown className="w-3 h-3 text-jb-muted" />
                                  ) : (
                                    <ChevronRight className="w-3 h-3 text-jb-muted" />
                                  )}
                                  <Table2 className="w-3.5 h-3.5 text-cyan-400" />
                                  <span className="font-semibold text-jb-text group-hover:text-jb-accent truncate">
                                    {tbl.name}
                                  </span>
                                </div>
                                <span className="text-[10px] text-jb-muted group-hover:text-jb-text">
                                  {tbl.columns.length}
                                </span>
                              </div>

                              {expandedNodes[`tbl-${tbl.name}`] && (
                                <div className="ml-4 pl-1 border-l border-jb-border/40 space-y-0.5 mt-0.5">
                                  {tbl.columns.map((col) => (
                                    <div
                                      key={col.name}
                                      className="flex items-center justify-between px-1 py-0.5 hover:bg-jb-hover rounded text-[10px]"
                                    >
                                      <div className="flex items-center space-x-1 text-jb-text truncate">
                                        {col.isPk ? (
                                          <Key className="w-3 h-3 text-amber-400 shrink-0" />
                                        ) : (
                                          <span className="w-3 text-center text-jb-muted">·</span>
                                        )}
                                        <span className={col.isPk ? 'text-amber-300 font-semibold truncate' : 'truncate'}>
                                          {col.name}
                                        </span>
                                      </div>
                                      <span className="text-[9px] text-jb-muted">{col.type}</span>
                                    </div>
                                  ))}
                                </div>
                              )}
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </aside>
  );
};
