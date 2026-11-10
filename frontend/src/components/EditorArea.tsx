import React from 'react';
import {
  Play,
  AlignLeft,
  Variable,
  Layers,
  FileCode,
  X,
  Plus
} from 'lucide-react';
import { SqlEditor } from './Editor';
import { ConnectionProfile } from '../types';
import { useI18n } from '../i18n';

interface EditorAreaProps {
  sql: string;
  onSqlChange: (sql: string) => void;
  currentConnection: ConnectionProfile | null;
  onRunQuery: () => void;
  onFormatQuery: () => void;
  onCheckVariables: () => void;
  onOpenMultiDbModal: () => void;
  isRunning: boolean;
}

export const EditorArea: React.FC<EditorAreaProps> = ({
  sql,
  onSqlChange,
  currentConnection,
  onRunQuery,
  onFormatQuery,
  onCheckVariables,
  onOpenMultiDbModal,
  isRunning,
}) => {
  const { t } = useI18n();
  const primaryColor = currentConnection?.environment.primary_color || '#3574f0';
  const envLevel = typeof currentConnection?.environment.level === 'string'
    ? currentConnection.environment.level.toUpperCase()
    : 'CUSTOM';

  return (
    <div className="flex-1 flex flex-col h-full bg-jb-bg overflow-hidden">
      {/* 1. DataGrip 스타일 상단 에디터 탭 바 */}
      <div className="h-9 bg-jb-header border-b border-jb-border flex items-center justify-between px-2 select-none">
        <div className="flex items-center space-x-1 h-full">
          <div className="flex items-center space-x-2 px-3 h-full bg-jb-bg text-jb-text font-medium text-xs border-r border-jb-border border-b-2 border-b-jb-accent">
            <FileCode className="w-3.5 h-3.5 text-jb-accent" />
            <span>console.sql</span>
            <span
              className="w-2 h-2 rounded-full inline-block ml-1"
              style={{ backgroundColor: primaryColor }}
              title={t('editor.connectionTitle', { name: currentConnection?.name ?? '' })}
            />
            <button className="p-0.5 hover:bg-jb-hover rounded text-jb-muted hover:text-jb-text">
              <X className="w-3 h-3" />
            </button>
          </div>

          <button
            title={t('editor.newConsole')}
            className="p-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded ml-1"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
        </div>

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
      <div className="h-8 bg-jb-panel border-b border-jb-border flex items-center justify-between px-2 select-none text-xs">
        <div className="flex items-center space-x-1">
          {/* 실행 버튼 (JetBrains Green 삼각형) */}
          <button
            onClick={onRunQuery}
            disabled={isRunning}
            title={t('editor.runTitle')}
            className="flex items-center space-x-1 px-2.5 py-1 bg-jb-success hover:brightness-110 rounded text-white font-bold transition disabled:opacity-50"
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span className="text-[11px]">{isRunning ? t('editor.running') : t('editor.run')}</span>
          </button>

          <div className="h-4 w-px bg-jb-border mx-1" />

          {/* SQL 포맷팅 */}
          <button
            onClick={onFormatQuery}
            title={t('editor.formatTitle')}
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
          <span>{t('editor.schema')}: <strong className="text-jb-text">public</strong></span>
          <span>|</span>
          <span>{t('editor.tx')}: <strong className="text-jb-success">Auto-Commit</strong></span>
        </div>
      </div>

      {/* 3. 에디터 본문 */}
      <div className="flex-1 w-full h-full relative overflow-hidden">
        <SqlEditor
          value={sql}
          onChange={onSqlChange}
          primaryColor={primaryColor}
          connectionUrl={currentConnection?.connection_url}
          onRunQuery={onRunQuery}
          onFormatQuery={onFormatQuery}
        />
      </div>
    </div>
  );
};
