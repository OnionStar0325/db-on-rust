import React, { useEffect, useMemo, useRef } from 'react';
import type { CursorObject } from '../utils/cursorObject';
import {
  Play,
  AlignLeft,
  Variable,
  Layers,
  Pencil,
  ListTree,
  Square,
  ScrollText,
  Check,
  Undo2,
  AlertCircle,
  X,
  Loader2,
  Settings as SettingsIcon
} from 'lucide-react';
import { SqlEditor, SelectionInfo, EditorChange, EditorDoc } from './Editor';
import { ActionId, useSettings } from '../settings';
import { ConnectionProfile, TxMode } from '../types';
import { useI18n } from '../i18n';
import type { RunMark } from '../tabs/tabs';

interface EditorAreaProps {
  /** 바깥에서 에디터 내용을 교체할 때만 rev 가 바뀐다 (입력 중에는 그대로) */
  doc: EditorDoc;
  /** 에디터 탭 id. 탭마다 Monaco 모델을 따로 두어 실행 취소/다시 실행 기록이 탭별로 남는다 */
  modelKey?: string;
  onSqlChange: (change: EditorChange) => void;
  currentConnection: ConnectionProfile | null;
  /** 콘솔 탭 바 (App 이 탭 상태를 소유) */
  tabBar: React.ReactNode;
  onAction: (action: ActionId) => void;
  onSelectionChange: (info: SelectionInfo) => void;
  /** 테이블 이름 Ctrl+클릭: 테이블 정의 탭을 연다 */
  onOpenTable?: (ref: { schema: string | null; name: string }) => void;
  /** 프로시저/함수 호출 이름 Ctrl+클릭: 정의를 새 탭에 연다 */
  onOpenRoutine?: (ref: { schema: string | null; name: string }) => void;
  /** 커서가 가리키는 오브젝트 (사이드바 트리 동기화) */
  onCursorObject?: (obj: CursorObject | null) => void;
  onCheckVariables: () => void;
  /** 멀티 DB 탭의 대상 접속 (일반 탭이면 null) */
  multiTargets: ConnectionProfile[] | null;
  /** 멀티 DB 탭의 대상 변경 */
  onEditTargets: () => void;
  /** 멀티 DB 탭 수동 커밋: 대상 접속 ID 별 커밋하지 않은 변경 여부 */
  multiPending?: Record<string, boolean>;
  isRunning: boolean;
  /** 실행 중인 문장을 취소할 수 없는지 (취소 버튼을 끈다) */
  cancelDisabled?: boolean;
  /** 현재 접속의 기본 스키마 (undefined: 조회 중, null: 알 수 없음) */
  schemaName: string | null | undefined;
  /** 활성 탭의 트랜잭션 모드 */
  txMode: TxMode;
  /** 커밋하지 않은 변경이 있는지 (수동 커밋 모드) */
  txPending: boolean;
  onTxModeChange: (mode: TxMode) => void;
  onCommit: () => void;
  onRollback: () => void;
  /** 마지막 실행의 오류 (에디터 아래에 표시). 없으면 null */
  runError?: { title: string; detail: string; offset?: number }[] | null;
  onDismissError?: () => void;
  /** 실행 표시: 실행 중/완료된 문장 위치 (에디터 왼쪽). 없으면 null */
  runMarks?: RunMark[] | null;
  /** 컬럼(열) 블록 선택 모드 활성화 여부 */
  columnMode?: boolean;
  /** 프로시저/함수 정의를 읽는 중 (탭을 먼저 열고 에디터 위에 읽는 중 표시) */
  sourceLoading?: boolean;
}

export const EditorArea: React.FC<EditorAreaProps> = ({
  doc,
  modelKey,
  onSqlChange,
  currentConnection,
  tabBar,
  onAction,
  onSelectionChange,
  onOpenTable,
  onOpenRoutine,
  onCursorObject,
  onCheckVariables,
  multiTargets,
  onEditTargets,
  multiPending,
  isRunning,
  cancelDisabled = false,
  schemaName,
  txMode,
  txPending,
  onTxModeChange,
  onCommit,
  onRollback,
  runError = null,
  onDismissError,
  runMarks = null,
  columnMode = false,
  sourceLoading = false,
}) => {
  const { t } = useI18n();
  const { settings } = useSettings();
  // 정의를 읽기 시작하면 읽는 중 표시로 포커스를 옮긴다
  const loadingRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (sourceLoading) loadingRef.current?.focus();
  }, [sourceLoading]);
  const keys = settings.keymap;
  const primaryColor = currentConnection?.environment.primary_color || '#336fe6';
  const envLevel = typeof currentConnection?.environment.level === 'string'
    ? currentConnection.environment.level.toUpperCase()
    : 'CUSTOM';
  const multi = multiTargets !== null;
  // 실행 오류 중 위치를 아는 것만 에디터에 마킹한다
  const errorMarks = useMemo(
    () =>
      (runError ?? [])
        .filter((e): e is typeof e & { offset: number } => typeof e.offset === 'number')
        .map((e) => ({ offset: e.offset, message: `**${e.title}**\n\n${e.detail}` })),
    [runError],
  );
  const envOf = (c: ConnectionProfile) =>
    typeof c.environment.level === 'string' ? c.environment.level.toUpperCase() : c.environment.level.custom;
  // 탭 바의 환경 색: 일반 탭은 현재 접속, 멀티 탭은 대상들의 환경 색 (중복 제거, 여러 색이면 위쪽 선을 나눠 칠한다)
  const envColors: string[] = multi
    ? [...new Set(multiTargets.map((c) => c.environment.primary_color))]
    : currentConnection
      ? [primaryColor]
      : [];
  const envTopLine =
    envColors.length <= 1
      ? envColors[0]
      : `linear-gradient(to right, ${envColors
          .map((c, i) => `${c} ${(i * 100) / envColors.length}% ${((i + 1) * 100) / envColors.length}%`)
          .join(', ')})`;

  return (
    <div className="flex-1 flex flex-col h-full bg-jb-bg overflow-hidden">
      {/* 1. DataGrip 스타일 상단 에디터 탭 바. 접속 환경 색을 위쪽 선(2px)과 옅은 배경으로 칠한다 (환경 이름 글자는 상태 표시줄에만) */}
      <div
        className="relative h-9 bg-jb-header border-b border-jb-border flex items-center justify-between px-2 select-none"
        style={
          envColors.length === 1
            ? { backgroundImage: `linear-gradient(${envColors[0]}1f, ${envColors[0]}1f)` }
            : undefined
        }
        title={currentConnection && !multi ? envLevel : undefined}
      >
        {envTopLine && (
          <span aria-hidden="true" className="absolute top-0 left-0 right-0 h-0.5" style={{ background: envTopLine }} />
        )}
        <div className="flex-1 min-w-0 h-full">{tabBar}</div>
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
            disabled={isRunning || multi}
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
              disabled={cancelDisabled}
              title={t('editor.cancelTitle', { key: keys.cancel })}
              className="flex items-center space-x-1 px-2 py-1 text-jb-error hover:bg-jb-hover rounded transition disabled:opacity-50 disabled:hover:bg-transparent disabled:cursor-not-allowed"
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

      {/* 2-1. 멀티 DB 탭: 대상 DB (언제든 변경 가능) */}
      {multi && (
        <div className="min-h-[28px] bg-jb-panel border-b border-jb-border flex items-center px-2 py-0.5 gap-1 select-none text-[11px] flex-wrap">
          <Layers className="w-3.5 h-3.5 text-jb-accent shrink-0" />
          <span className="text-jb-muted shrink-0 mr-1">{t('multi.targets', { n: multiTargets.length })}</span>
          {multiTargets.length === 0 ? (
            <span className="text-jb-warn">{t('multi.noTargets')}</span>
          ) : (
            multiTargets.map((c) => (
              <span
                key={c.id}
                title={`${c.name} · ${envOf(c)}`}
                className="flex items-center space-x-1 px-1.5 py-0.5 rounded border border-jb-border bg-jb-bg text-jb-text max-w-[180px]"
              >
                <span className="w-1.5 h-1.5 rounded-full inline-block shrink-0" style={{ backgroundColor: c.environment.primary_color }} />
                <span className="truncate">{c.name}</span>
                {multiPending?.[c.id] && (
                  <span className="text-jb-warn text-[9px] font-mono font-bold shrink-0" title={t('tx.pendingTitle')}>
                    TX
                  </span>
                )}
              </span>
            ))
          )}
          <button
            onClick={onEditTargets}
            disabled={isRunning}
            title={t('multi.editTargetsTitle')}
            className="flex items-center space-x-1 px-1.5 py-0.5 ml-1 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded disabled:opacity-50 shrink-0"
          >
            <Pencil className="w-3 h-3" />
            <span>{t('multi.editTargets')}</span>
          </button>
        </div>
      )}

      {/* 3. 에디터 본문 */}
      <div className={`flex-1 w-full relative overflow-hidden ${runError?.length ? 'min-h-0' : 'h-full'}`}>
        <SqlEditor
          doc={doc}
          modelKey={modelKey}
          onChange={onSqlChange}
          primaryColor={primaryColor}
          connectionUrl={currentConnection?.connection_url}
          connectionId={currentConnection?.id}
          validateKey={currentConnection?.warn_nolock ? 'nolock' : ''}
          onAction={onAction}
          onSelectionChange={onSelectionChange}
          onOpenTable={onOpenTable}
          onOpenRoutine={onOpenRoutine}
          onCursorObject={onCursorObject}
          errorMarks={errorMarks}
          runMarks={runMarks}
          columnMode={columnMode}
        />
        {sourceLoading && (
          // 읽는 동안 에디터를 덮고 포커스를 가져와 입력을 막는다 (읽은 정의가 입력 내용을 덮어쓰지 않도록)
          <div role="status" tabIndex={-1} ref={loadingRef} className="absolute inset-0 z-10 bg-jb-bg flex items-start gap-2 px-3 py-2 text-[11px] text-jb-muted outline-none">
            <Loader2 className="w-3.5 h-3.5 animate-spin" />
            {t('app.routineLoading')}
          </div>
        )}
      </div>

      {/* 4. 실행 오류: 팝업 대신 에디터 아래에 둔다. X 로 지우고, 다음 실행 때 지워진다 */}
      {runError && runError.length > 0 && (
        <div role="alert" className="shrink-0 max-h-40 flex items-start gap-2 px-3 py-1.5 bg-jb-bg border-t-2 border-t-jb-error text-[11px]">
          <AlertCircle className="w-3.5 h-3.5 mt-0.5 shrink-0 text-jb-error" />
          <div className="flex-1 min-w-0 overflow-auto max-h-36 space-y-1 select-text">
            {runError.map((e, i) => (
              <div key={i}>
                <div className="font-semibold text-jb-error">{e.title}</div>
                <pre className="whitespace-pre-wrap break-words font-mono text-jb-text">{e.detail}</pre>
              </div>
            ))}
          </div>
          {onDismissError && (
            <button
              onClick={onDismissError}
              title={t('editor.dismissError')}
              aria-label={t('editor.dismissError')}
              className="p-0.5 shrink-0 text-jb-muted hover:text-jb-text hover:bg-jb-hover rounded"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>
      )}
    </div>
  );
};
