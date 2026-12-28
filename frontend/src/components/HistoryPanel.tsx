import React, { useEffect, useState } from 'react';
import { useMessage } from './MessageDialog';
import { CheckCircle2, CornerDownLeft, Play, Search, Trash2, XCircle } from 'lucide-react';
import { useI18n } from '../i18n';
import type { ConnectionProfile } from '../types';
import { clearHistory, fetchHistory, HistoryEntry, historyTime, sqlOneLine } from '../utils/history';
import { localizeServerNote } from '../utils/serverNotes';

interface HistoryPanelProps {
  connections: ConnectionProfile[];
  /** 현재 접속 (실행은 이 접속의 기록만 할 수 있다) */
  currentConnectionId: string | null;
  /** 바뀌면 목록을 다시 읽는다 (새 실행이 끝났을 때 등) */
  refreshKey: number;
  /** 에디터의 커서 위치에 SQL 을 넣는다 */
  onInsert: (sql: string) => void;
  /** 현재 접속에서 이 SQL 을 실행한다 (확인 창·변수 입력은 일반 실행과 같다) */
  onRun: (sql: string) => void;
  /** 지금 실행할 수 있는지 (실행 중이거나 멀티 DB 탭이면 false) */
  canRun: boolean;
}

/** 하단 패널의 실행 기록 탭: 검색, 접속 범위, 더블클릭으로 에디터에 넣기, 현재 접속이면 다시 실행 */
export const HistoryPanel: React.FC<HistoryPanelProps> = ({ connections, currentConnectionId, refreshKey, onInsert, onRun, canRun }) => {
  const { t } = useI18n();
  const message = useMessage();
  const [query, setQuery] = useState('');
  const [allConnections, setAllConnections] = useState(false);
  const [items, setItems] = useState<HistoryEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const scope = allConnections ? null : currentConnectionId;

  useEffect(() => {
    if (!allConnections && !currentConnectionId) {
      setItems([]);
      return;
    }
    let alive = true;
    // 입력 중에는 잠깐 기다렸다가 읽는다
    const timer = setTimeout(() => {
      fetchHistory(scope, query)
        .then((list) => alive && (setItems(list), setError(null)))
        .catch((e) => alive && setError(String(e)));
    }, 150);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [scope, query, refreshKey, reload, allConnections, currentConnectionId]);

  const nameOf = (id: string) => connections.find((c) => c.id === id)?.name ?? id;
  const clear = async () => {
    const label = allConnections ? t('history.scopeAll') : nameOf(currentConnectionId ?? '');
    if (!(await message.confirm({ message: t('history.clearConfirm', { scope: label }), danger: true }))) return;
    await clearHistory(scope).catch((e) => setError(String(e)));
    setReload((n) => n + 1);
  };

  return (
    <div className="flex-1 min-h-0 flex flex-col bg-jb-bg">
      <div className="shrink-0 flex items-center gap-2 px-2 py-1 border-b border-jb-border bg-jb-panel text-[11px]">
        <div className="flex items-center space-x-1 bg-jb-bg border border-jb-border rounded px-1.5">
          <Search className="w-3 h-3 text-jb-muted shrink-0" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t('history.search')}
            className="bg-transparent py-0.5 text-[11px] text-jb-text font-mono focus:outline-none w-48"
          />
        </div>
        <label className="flex items-center space-x-1 text-jb-muted cursor-pointer">
          <input type="checkbox" checked={allConnections} onChange={(e) => setAllConnections(e.target.checked)} className="accent-jb-accent" />
          <span>{t('history.scopeAll')}</span>
        </label>
        <span className="flex-1" />
        <span className="text-jb-muted">{t('history.count', { n: items.length })}</span>
        <button
          onClick={clear}
          disabled={items.length === 0}
          title={t('history.clear')}
          className="flex items-center space-x-1 px-1.5 py-0.5 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover disabled:opacity-40 disabled:cursor-not-allowed"
        >
          <Trash2 className="w-3 h-3" />
          <span>{t('history.clear')}</span>
        </button>
      </div>

      <div className="flex-1 min-h-0 overflow-auto font-mono text-[11px]">
        {error && <div className="px-3 py-2 text-jb-error">{error}</div>}
        {!error && items.length === 0 && <div className="px-3 py-3 text-jb-muted font-sans">{t('history.empty')}</div>}
        {items.map((e, i) => {
          const runnable = canRun && e.connection_id === currentConnectionId;
          return (
            <div
              key={`${e.time_ms}-${i}`}
              onDoubleClick={() => onInsert(e.sql)}
              title={e.sql}
              className="group flex items-center gap-2 px-2 py-1 border-b border-jb-border/40 hover:bg-jb-hover cursor-default"
            >
              {e.success ? (
                <CheckCircle2 className="w-3 h-3 shrink-0 text-jb-success" aria-label={t('history.ok')} />
              ) : (
                <XCircle className="w-3 h-3 shrink-0 text-jb-error" aria-label={t('history.failed')} />
              )}
              <span className="shrink-0 text-jb-muted w-[120px] truncate">{historyTime(e.time_ms)}</span>
              {allConnections && <span className="shrink-0 text-jb-muted w-[120px] truncate font-sans">{nameOf(e.connection_id)}</span>}
              <span className="flex-1 min-w-0 truncate text-jb-text">{sqlOneLine(e.sql)}</span>
              <span className="shrink-0 text-jb-muted">
                {e.success
                  ? `${e.duration_ms} ms · ${e.rows !== undefined ? t('history.rows', { n: e.rows }) : t('history.affected', { n: e.affected ?? 0 })}`
                  : <span className="text-jb-error" title={e.error && localizeServerNote(e.error, t)}>{t('history.failed')}</span>}
              </span>
              <span className="shrink-0 flex items-center opacity-0 group-hover:opacity-100 focus-within:opacity-100">
                <button
                  onClick={() => onInsert(e.sql)}
                  title={t('history.insert')}
                  className="p-0.5 rounded text-jb-muted hover:text-jb-text hover:bg-jb-border"
                >
                  <CornerDownLeft className="w-3 h-3" />
                </button>
                <button
                  onClick={() => runnable && onRun(e.sql)}
                  disabled={!runnable}
                  title={runnable ? t('history.run') : t('history.runOther')}
                  className="p-0.5 rounded text-jb-success hover:bg-jb-border disabled:opacity-30 disabled:cursor-not-allowed"
                >
                  <Play className="w-3 h-3" />
                </button>
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
};
