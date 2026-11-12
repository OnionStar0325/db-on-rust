import React from 'react';
import { FileCode, ListFilter, Plus, X } from 'lucide-react';
import { useI18n } from '../i18n';

export interface TabItem {
  id: string;
  name: string;
  /** 접속 환경 색상 */
  color: string;
  /** 적용 대기 중인 변경이 있는지 */
  dirty: boolean;
  /** 커밋하지 않은 트랜잭션 변경이 있는지 (수동 커밋 모드) */
  txPending?: boolean;
  connectionName: string;
  /** SQL 첫 줄 미리보기 */
  preview: string;
}

interface TabBarProps {
  tabs: TabItem[];
  activeId: string;
  /** 단일 탭 모드: 활성 탭 하나만 표시하고 나머지는 Ctrl+E 목록으로 전환 */
  singleTab: boolean;
  switchKey: string;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onAdd: () => void;
  onRename: (id: string, name: string) => void;
  onOpenSwitcher: () => void;
}

export const TabBar: React.FC<TabBarProps> = ({
  tabs, activeId, singleTab, switchKey, onSelect, onClose, onAdd, onRename, onOpenSwitcher,
}) => {
  const { t } = useI18n();
  const visible = singleTab ? tabs.filter((x) => x.id === activeId) : tabs;

  const rename = (tab: TabItem) => {
    const name = window.prompt(t('tab.rename'), tab.name);
    if (name && name.trim()) onRename(tab.id, name.trim());
  };

  return (
    <div className="flex items-center h-full min-w-0">
      <div className="flex items-center h-full min-w-0 overflow-x-auto">
        {visible.map((tab) => {
          const active = tab.id === activeId;
          return (
            <div
              key={tab.id}
              onClick={() => onSelect(tab.id)}
              onDoubleClick={() => rename(tab)}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  onClose(tab.id);
                }
              }}
              title={`${tab.connectionName}${tab.preview ? '\n' + tab.preview : ''}`}
              className={`group shrink-0 flex items-center space-x-1.5 px-3 h-full text-xs border-r border-jb-border cursor-pointer select-none ${
                active
                  ? 'bg-jb-bg text-jb-text font-medium border-b-2 border-b-jb-accent'
                  : 'text-jb-muted hover:text-jb-text hover:bg-jb-hover'
              }`}
            >
              <FileCode className="w-3.5 h-3.5 text-jb-accent" />
              <span className="max-w-[140px] truncate">{tab.name}.sql</span>
              <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: tab.color }} />
              {tab.dirty && <span className="text-jb-warn text-[10px]">●</span>}
              {tab.txPending && (
                <span className="text-jb-warn text-[9px] font-mono font-bold" title={t('tx.pendingTitle')}>
                  TX
                </span>
              )}
              <button
                title={t('tab.close')}
                onClick={(e) => {
                  e.stopPropagation();
                  onClose(tab.id);
                }}
                className={`p-0.5 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-text ${
                  active ? '' : 'opacity-0 group-hover:opacity-100'
                }`}
              >
                <X className="w-3 h-3" />
              </button>
            </div>
          );
        })}
      </div>

      <button
        title={t('tab.new')}
        onClick={onAdd}
        className="shrink-0 p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded ml-1"
      >
        <Plus className="w-3.5 h-3.5" />
      </button>
      <button
        title={t('tab.openList', { key: switchKey })}
        onClick={onOpenSwitcher}
        className="shrink-0 flex items-center space-x-0.5 p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
      >
        <ListFilter className="w-3.5 h-3.5" />
        {singleTab && <span className="text-[10px]">{tabs.length}</span>}
      </button>
    </div>
  );
};
