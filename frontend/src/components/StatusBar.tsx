import React from 'react';
import { Database, ShieldCheck, Clock, Layers, Plug, Unplug, Loader2, BoxSelect, AlertCircle } from 'lucide-react';
import { ConnState, ConnectionProfile, PoolStatus, QueryResult, dbTimeOf, openConnectionsOf } from '../types';
import { LanguageSwitcher } from './LanguageSwitcher';
import { useI18n } from '../i18n';
import { localizeServerNote } from '../utils/serverNotes';

interface StatusBarProps {
  currentConnection: ConnectionProfile | null;
  queryResult: QueryResult | null;
  dirtyCount: number;
  /** 서버 커서에 더 가져올 행이 남음 */
  hasMore?: boolean;
  /** 에디터 내용의 줄바꿈 방식 */
  eol: 'LF' | 'CRLF';
  /** 현재 접속의 커넥션 풀 상태 */
  pool?: PoolStatus | null;
  /** 현재 접속의 연결 상태 */
  connState?: ConnState;
  /** 접속 실패 메시지 (connState 가 error 일 때 마우스를 올리면 표시) */
  connError?: string | null;
  /** 에디터 컬럼 선택 모드가 켜져 있으면 표시 */
  columnMode?: boolean;
}

export const StatusBar: React.FC<StatusBarProps> = ({
  currentConnection,
  queryResult,
  dirtyCount,
  hasMore = false,
  eol,
  pool = null,
  connState = 'none',
  connError = null,
  columnMode = false,
}) => {
  const { t } = useI18n();
  const primaryColor = currentConnection?.environment.primary_color || '#336fe6';
  const envLevel = typeof currentConnection?.environment.level === 'string'
    ? currentConnection.environment.level.toUpperCase()
    : 'CUSTOM';

  return (
    <footer className="h-6 bg-jb-panel border-t border-jb-border flex items-center justify-between gap-3 px-3 text-[11px] text-jb-muted select-none font-mono shrink-0 whitespace-nowrap overflow-hidden">
      {/* 좌측: 현재 세션 & 환경 정보 */}
      <div className="flex items-center space-x-3 min-w-0 shrink-0">
        <div className="flex items-center space-x-1.5 text-jb-text font-semibold">
          <Database className="w-3.5 h-3.5 text-jb-accent" />
          <span>{currentConnection?.name || t('status.noConnection')}</span>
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

        {connState !== 'none' && (
          <div
            className={`flex items-center space-x-1 ${connState === 'error' ? 'text-jb-error' : 'text-jb-muted'}`}
            role="status"
            data-testid="conn-state"
            title={
              connState === 'error'
                ? `${t('conn.state.error')}: ${localizeServerNote(connError ?? '', t)}`
                : t('conn.stateTitle', {
                    state: t(`conn.state.${connState}`),
                    open: pool ? openConnectionsOf(pool) : 0,
                    sessions: pool?.sessions ?? 0,
                  })
            }
          >
            {connState === 'error' ? (
              <AlertCircle className="w-3 h-3" />
            ) : connState === 'connected' ? (
              <Plug className="w-3 h-3 text-jb-success" />
            ) : connState === 'connecting' ? (
              <Loader2 className="w-3 h-3 motion-safe:animate-spin" />
            ) : (
              <Unplug className="w-3 h-3" />
            )}
            <span>{t(`conn.state.${connState}`)}</span>
          </div>
        )}

        <div className="flex items-center space-x-1 text-jb-muted">
          <ShieldCheck className="w-3 h-3 text-jb-success" />
          <span>{currentConnection?.read_only ? t('status.readOnly') : t('status.readWrite')}</span>
        </div>
      </div>

      {/* 우측: 쿼리 통계, 인코딩, 버퍼 상태 */}
      <div className="flex items-center space-x-3 min-w-0 overflow-hidden">
        {dirtyCount > 0 && (
          <span className="text-jb-warn font-semibold">
            {t('status.pending', { n: dirtyCount })}
          </span>
        )}

        {columnMode && (
          <div role="status" className="flex items-center space-x-1 text-jb-muted">
            <BoxSelect className="w-3 h-3 text-jb-accent" />
            <span>{t('editor.columnMode')}</span>
          </div>
        )}

        {queryResult && (
          <div className="flex items-center space-x-1 text-jb-text">
            <Clock className="w-3 h-3 text-jb-muted" />
            <span title={t('bottom.timeTitle', { total: queryResult.execution_time_ms, db: dbTimeOf(queryResult), connect: queryResult.connect_time_ms ?? 0 })}>
              {queryResult.execution_time_ms} ms · {t('bottom.dbTime')} {dbTimeOf(queryResult)} ms
            </span>
            <span>{t(hasMore ? 'status.rowsMore' : 'status.rows', { n: queryResult.total_rows })}</span>
          </div>
        )}

        {pool && (
          <span
            className="text-jb-muted"
            title={t('status.poolTitle', { inUse: pool.in_use, idle: pool.idle, fetching: pool.fetching ?? 0, max: pool.max_size, opened: pool.opened, reused: pool.reused, idleMin: Math.round(pool.idle_timeout_secs / 60) })}
          >
            {pool.extra
              ? t('status.poolExtra', { open: pool.in_use + pool.idle + (pool.fetching ?? 0), max: pool.max_size, extra: pool.extra })
              : t('status.pool', { open: pool.in_use + pool.idle + (pool.fetching ?? 0), max: pool.max_size })}
          </span>
        )}

        <LanguageSwitcher />

        <div className="flex items-center space-x-1 text-jb-muted" title={t('status.eol')}>
          <Layers className="w-3 h-3" />
          <span>{eol}</span>
        </div>
      </div>
    </footer>
  );
};
