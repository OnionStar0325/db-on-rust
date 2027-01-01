import React, { useState } from 'react';
import { ChevronDown, Columns2, FileCode, Layers, ListFilter, Pencil, Plus, Rows2, SquareX, TableProperties, X } from 'lucide-react';
import { ContextMenu, ContextMenuState } from './ContextMenu';
import { useI18n } from '../i18n';
import { tabLabel } from '../app/helpers';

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
  /** 멀티 DB 탭인지 */
  multi?: boolean;
  /** 테이블 정의 탭인지 (SQL 이 없어 .sql 을 붙이지 않는다) */
  table?: boolean;
}

interface TabBarProps {
  tabs: TabItem[];
  activeId: string;
  /** 단일 탭 모드: 활성 탭 하나만 표시하고 나머지는 Ctrl+E 목록으로 전환 */
  singleTab: boolean;
  switchKey: string;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  /** 여러 탭 닫기 (우클릭 메뉴의 다른 탭/오른쪽 탭/모두 닫기) */
  onCloseMany: (ids: string[]) => void;
  onAdd: () => void;
  /** 멀티 DB 탭 추가 */
  onAddMulti: () => void;
  onRename: (id: string, name: string) => void;
  onOpenSwitcher: () => void;
  /** 이 탭 바의 창에 포커스가 있는지 (에디터를 나눴을 때 포커스 없는 창의 활성 탭은 밑줄을 흐리게) */
  focused?: boolean;
  /** 탭을 새 창으로 옮겨 오른쪽/아래로 분할 (우클릭 메뉴) */
  onSplit?: (id: string, side: 'right' | 'down') => void;
  /** 이 탭 바의 창 닫기 (탭은 이웃 창으로 옮긴다). 창이 하나면 없다 */
  onClosePane?: () => void;
}

export const TabBar: React.FC<TabBarProps> = ({
  tabs, activeId, singleTab, switchKey, onSelect, onClose, onCloseMany, onAdd, onAddMulti, onRename, onOpenSwitcher,
  focused = true, onSplit, onClosePane,
}) => {
  const { t } = useI18n();
  const visible = singleTab ? tabs.filter((x) => x.id === activeId) : tabs;

  const rename = (tab: TabItem) => {
    const name = window.prompt(t('tab.rename'), tab.name);
    if (name && name.trim()) onRename(tab.id, name.trim());
  };

  const [menu, setMenu] = useState<ContextMenuState | null>(null);
  const openMenu = (e: React.MouseEvent, tab: TabItem) => {
    e.preventDefault();
    const idx = tabs.findIndex((x) => x.id === tab.id);
    const others = tabs.filter((x) => x.id !== tab.id).map((x) => x.id);
    const right = tabs.slice(idx + 1).map((x) => x.id);
    setMenu({
      x: e.clientX,
      y: e.clientY,
      title: tabLabel(tab.name, tab.table),
      items: [
        { label: t('ctx.renameTab'), icon: Pencil, shortcut: t('ctx.doubleClick'), onSelect: () => rename(tab) },
        'separator',
        { label: t('tab.close'), icon: X, onSelect: () => onClose(tab.id) },
        { label: t('ctx.closeOthers'), disabled: others.length === 0, onSelect: () => onCloseMany(others) },
        { label: t('ctx.closeRight'), disabled: right.length === 0, onSelect: () => onCloseMany(right) },
        { label: t('ctx.closeAll'), onSelect: () => onCloseMany(tabs.map((x) => x.id)) },
        ...(onSplit
          ? [
              'separator' as const,
              { label: t('pane.splitRight'), icon: Columns2, onSelect: () => onSplit(tab.id, 'right') },
              { label: t('pane.splitDown'), icon: Rows2, onSelect: () => onSplit(tab.id, 'down') },
            ]
          : []),
        ...(onClosePane ? [{ label: t('pane.close'), icon: SquareX, onSelect: onClosePane }] : []),
      ],
    });
  };

  // + 옆 화살표: 일반 탭 / 멀티 DB 탭 중 골라서 추가
  const openAddMenu = (e: React.MouseEvent<HTMLButtonElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    setMenu({
      x: r.left,
      y: r.bottom + 2,
      items: [
        { label: t('tab.newSql'), icon: FileCode, onSelect: onAdd },
        { label: t('tab.newMulti'), icon: Layers, onSelect: onAddMulti },
      ],
    });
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
              onContextMenu={(e) => openMenu(e, tab)}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  onClose(tab.id);
                }
              }}
              title={`${tab.connectionName}${tab.preview ? '\n' + tab.preview : ''}`}
              className={`group shrink-0 flex items-center space-x-1.5 px-3 h-full text-xs border-r border-jb-border cursor-pointer select-none ${
                active
                  ? `bg-jb-bg text-jb-text font-medium border-b-2 ${focused ? 'border-b-jb-accent' : 'border-b-jb-borderLight'}`
                  : 'text-jb-muted hover:text-jb-text hover:bg-jb-hover'
              }`}
            >
              {tab.multi ? (
                <Layers className="w-3.5 h-3.5 text-jb-accent" />
              ) : tab.table ? (
                <TableProperties className="w-3.5 h-3.5 text-jb-accent" />
              ) : (
                <FileCode className="w-3.5 h-3.5 text-jb-accent" />
              )}
              <span className="max-w-[140px] truncate">{tabLabel(tab.name, tab.table)}</span>
              {!tab.multi && <span className="w-2 h-2 rounded-full inline-block" style={{ backgroundColor: tab.color }} />}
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
        title={t('tab.newKind')}
        aria-haspopup="menu"
        onClick={openAddMenu}
        className="shrink-0 p-1 -ml-0.5 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
      >
        <ChevronDown className="w-3 h-3" />
      </button>
      <button
        title={t('tab.openList', { key: switchKey })}
        onClick={onOpenSwitcher}
        className="shrink-0 flex items-center space-x-0.5 p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
      >
        <ListFilter className="w-3.5 h-3.5" />
        {singleTab && <span className="text-[10px]">{tabs.length}</span>}
      </button>

      {menu && <ContextMenu {...menu} onClose={() => setMenu(null)} />}
    </div>
  );
};
