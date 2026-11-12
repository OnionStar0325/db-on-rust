import React from 'react';
import {
  Play,
  AlignLeft,
  Variable,
  Layers,
  FileCode,
  X,
  Plus,
  ListTree,
  Square,
  ScrollText,
  Check,
  Undo2,
  Settings as SettingsIcon
} from 'lucide-react';
import { SqlEditor, SelectionInfo, EditorDoc } from './Editor';
import { ActionId, useSettings } from '../settings';
import { ConnectionProfile, TxMode } from '../types';
import { useI18n } from '../i18n';

interface EditorAreaProps {
  /** 바깥에서 에디터 내용을 교체할 때만 rev 가 바뀐다 (입력 중에는 그대로) */
  doc: EditorDoc;
  onSqlChange: (sql: string) => void;
  currentConnection: ConnectionProfile | null;
  /** 콘솔 탭 바 (App 이 탭 상태를 소유) */
  tabBar: React.ReactNode;
  onAction: (action: ActionId) => void;
  onSelectionChange: (info: SelectionInfo) => void;
  onCheckVariables: () => void;
  onOpenMultiDbModal: () => void;
  isRunning: boolean;
  /** 현재 접속의 기본 스키마 (undefined: 조회 중, null: 알 수 없음) */
  schemaName: string | null | undefined;
  /** 활성 탭의 트랜잭션 모드 */
  txMode: TxMode;
  /** 커밋하지 않은 변경이 있는지 (수동 커밋 모드) */
  txPending: boolean;
  onTxModeChange: (mode: TxMode) => void;
  onCommit: () => void;
  onRollback: () => void;
}

export const EditorArea: React.FC<EditorAreaProps> = ({
  doc,
  onSqlChange,
  currentConnection,
  tabBar,
  onAction,
  onSelectionChange,
  onCheckVariables,
  onOpenMultiDbModal,
  isRunning,
  schemaName,
  txMode,
  txPending,
  onTxModeChange,
  onCommit,
  onRollback,
}) => {
  const { t } = useI18n();
  const { settings } = useSettings();
  const keys = settings.keymap;
  const primaryColor = currentConnection?.environment.primary_color || '#336fe6';
  const envLevel = typeof currentConnection?.environment.level === 'string'
    ? currentConnection.environment.level.toUpperCase()
    : 'CUSTOM';

  return (
    <div className="flex-1 flex flex-col h-full bg-jb-bg overflow-hidden">
      {/* 1. DataGrip 스타일 상단 에디터 탭 바 */}
      <div className="h-9 bg-jb-header border-b border-jb-border flex items-center justify-between px-2 select-none">
        <div className="flex-1 min-w-0 h-full">{tabBar}</div>

        {/* 우측 환경 뱃지 */}
        {currentConnection && (
          <div className="flex items-center space-x-2">
            <span
              className="text-[10px] font-bold px-2 py-0.5 rounded border tracking-wide uppercase font-mono shadow-sm"
              style={{
                backgroundColor: `${primaryColor}22`,
                color: primaryColor,
                borderColor: `${primaryColor}55`,
              }}
            >
              ● {envLevel}
            </span>
          </div>
        )}
      </div>

      {/* 2. DataGrip 스타일 쿼리 실행 툴바 */}
      <div className="h-8 bg-jb-panel border-b border-jb-border flex items-center justify-between px-2 select-none text-xs whitespace-nowrap overflow-x-auto">
        <div className="flex items-center space-x-1">
          {/* 실행 버튼 (JetBrains Green 삼각형) */}
          <button
            onClick={() => onAction('run')}
            disabled={isRunning}
            title={t('editor.runTitle', { key: keys.run })}
            className="flex items-center space-x-1 px-2.5 py-1 bg-jb-success hover:brightness-110 rounded text-jb-bg font-bold transition disabled:opacity-50"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span className="text-[11px]">{isRunning ? t('editor.running') : t('editor.run')}</span>
          </button>

          <div className="h-4 w-px bg-jb-border mx-1" />
          <button
            onClick={() => onAction('runScript')}
            disabled={isRunning}
            title={t('editor.runScriptTitle', { key: keys.runScript })}
            className="flex items-center space-x-1 px-2 py-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded transition disabled:opacity-50"
          >
            <ScrollText className="w-3.5 h-3.5 text-jb-icon" />
            <span className="text-[11px]">{t('editor.runScript')}</span>
          </button>

          <button
            onClick={() => onAction('explain')}
            disabled={isRunning}
            title={t('editor.explainTitle', { key: keys.explain })}
            className="flex items-center space-x-1 px-2 py-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded transition disabled:opacity-50"
          >
            <ListTree className="w-3.5 h-3.5 text-jb-icon" />
            <span className="text-[11px]">{t('editor.explain')}</span>
          </button>

          {/* 수동 커밋 모드: 커밋 / 롤백 */}
          {txMode === 'manual' && (
            <>
              <div className="h-4 w-px bg-jb-border mx-1" />
              <button
                onClick={onCommit}
                disabled={isRunning || !txPending}
                title={t('tx.commitTitle')}
                className="flex items-center space-x-1 px-2 py-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded transition disabled:opacity-50"
              >
                <Check className="w-3.5 h-3.5 text-jb-icon" />
                <span className="text-[11px]">{t('tx.commit')}</span>
              </button>
              <button
                onClick={onRollback}
                disabled={isRunning || !txPending}
                title={t('tx.rollbackTitle')}
                className="flex items-center space-x-1 px-2 py-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded transition disabled:opacity-50"
              >
                <Undo2 className="w-3.5 h-3.5 text-jb-icon" />
                <span className="text-[11px]">{t('tx.rollback')}</span>
              </button>
            </>
          )}

          {isRunning && (
            <button
              onClick={() => onAction('cancel')}
              title={t('editor.cancelTitle', { key: keys.cancel })}
              className="flex items-center space-x-1 px-2 py-1 text-red-400 hover:bg-jb-hover rounded transition"
            >
              <Square className="w-3.5 h-3.5 fill-current" />
              <span className="text-[11px]">{t('editor.cancel')}</span>
            </button>
          )}


          {/* SQL 포맷팅 */}
          <button
            onClick={() => onAction('format')}
            title={t('editor.formatTitle', { key: keys.format })}
            className="flex items-center space-x-1 px-2 py-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded transition"
          >
            <AlignLeft className="w-3.5 h-3.5 text-jb-icon" />
            <span className="text-[11px]">{t('editor.format')}</span>
          </button>

          {/* 변수 바인딩 */}
          <button
            onClick={onCheckVariables}
            title={t('editor.variablesTitle')}
            className="flex items-center space-x-1 px-2 py-1 text-jb-warn hover:bg-jb-hover rounded transition"
          >
            <Variable className="w-3.5 h-3.5" />
            <span className="text-[11px]">{t('editor.variables')}</span>
          </button>

          {/* 멀티 DB 동시 실행 */}
          <button
            onClick={onOpenMultiDbModal}
            title={t('editor.multiDbTitle')}
            className="flex items-center space-x-1 px-2 py-1 text-purple-400 hover:bg-jb-hover rounded transition"
          >
            <Layers className="w-3.5 h-3.5" />
            <span className="text-[11px]">{t('editor.multiDb')}</span>
          </button>
        </div>

        <div className="flex items-center space-x-2 text-[11px] text-jb-muted font-mono">
          <span>{t('editor.schema')}: <strong className="text-jb-text">{schemaName === undefined ? '…' : schemaName ?? '-'}</strong></span>
          <span>|</span>
          <button
            onClick={() => onTxModeChange(txMode === 'manual' ? 'auto' : 'manual')}
            disabled={isRunning}
            title={t('tx.switchTitle', { mode: t(txMode === 'manual' ? 'tx.manual' : 'tx.auto') })}
            className="flex items-center space-x-1 px-1.5 py-0.5 rounded hover:bg-jb-hover disabled:opacity-50"
          >
            <span>{t('editor.tx')}:</span>
            <strong className="text-jb-text">
              {t(txMode === 'manual' ? 'tx.manual' : 'tx.auto')}
            </strong>
            {txPending && (
              <span className="text-jb-warn" title={t('tx.pendingTitle')}>
                ● {t('tx.pending')}
              </span>
            )}
          </button>
          <button
            onClick={() => onAction('settings')}
            title={t('settings.open', { key: keys.settings })}
            className="p-1 ml-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
          >
            <SettingsIcon className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      {/* 3. 에디터 본문 */}
      <div className="flex-1 w-full h-full relative overflow-hidden">
        <SqlEditor
          doc={doc}
          onChange={onSqlChange}
          primaryColor={primaryColor}
          connectionUrl={currentConnection?.connection_url}
          onAction={onAction}
          onSelectionChange={onSelectionChange}
        />
      </div>
    </div>
  );
};
