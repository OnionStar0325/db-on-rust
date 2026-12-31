import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useMessage } from './MessageDialog';
import { X, RefreshCw, Trash2, Plus, ListPlus, Loader2, AlertCircle, CheckCircle2 } from 'lucide-react';
import { ConnectionProfile } from '../types';
import { useI18n } from '../i18n';
import { dbKindFromUrl } from '../utils/dbKind';
import { postJson } from '../utils/api';
import { localizeServerNote } from '../utils/serverNotes';

interface StatusItem {
  name: string;
  cached: boolean;
  loading: boolean;
  tables: number;
  views: number;
  /** 프로시저 + 함수 (지원하지 않는 DB 는 0) */
  routines?: number;
  synonyms?: number;
  /** 시퀀스 (지원하지 않는 DB 나 이전 서버 응답은 0) */
  sequences?: number;
  columns: number;
  loaded_at_ms: number;
  error: string | null;
}

interface CacheStatus {
  configured: string[];
  auto: boolean;
  /** 공용 캐시 이름 (null = 로컬 캐시) */
  shared_cache?: string | null;
  schemas: StatusItem[];
}

interface Props {
  isOpen: boolean;
  connection: ConnectionProfile | null;
  onClose: () => void;
  /** 대상 스키마 목록을 접속 프로필에 저장 (오류 메시지 또는 null) */
  onSaveSchemas: (schemas: string[]) => Promise<string | null>;
  /** 캐시 내용이 바뀌었음을 알림 (사이드바 트리 갱신용) */
  onChanged: () => void;
}

const inputCls =
  'bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono';
const btnCls =
  'flex items-center space-x-1 px-2 py-1 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover disabled:opacity-40';

export const SchemaCacheModal: React.FC<Props> = ({ isOpen, connection, onClose, onSaveSchemas, onChanged }) => {
  const { t } = useI18n();
  const message = useMessage();
  const [status, setStatus] = useState<CacheStatus | null>(null);
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [newName, setNewName] = useState('');
  const [available, setAvailable] = useState<string[] | null>(null);
  const [browsing, setBrowsing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const kind = connection ? dbKindFromUrl(connection.connection_url) : 'sqlite';

  const call = useCallback(
    async (path: string, extra: Record<string, unknown> = {}) => {
      const res = await postJson(path, { kind, connection_url: connection?.connection_url, connection_id: connection?.id, ...extra });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      return res.json();
    },
    [kind, connection?.connection_url, connection?.id],
  );

  const loadStatus = useCallback(async () => {
    if (!connection) return;
    try {
      setStatus(await call('/api/cache/status'));
    } catch (e) {
      setError(String(e));
    }
  }, [call, connection]);

  useEffect(() => {
    if (!isOpen) return;
    setError(null);
    setAvailable(null);
    setNewName('');
    loadStatus();
  }, [isOpen, loadStatus, connection?.id, connection?.cache_schemas?.join(',')]);

  // 적재 중인 스키마가 있으면 끝날 때까지 상태를 다시 읽는다 (열 때 읽은 loading 값이 그대로 남지 않도록).
  // 적재가 끝나면 사이드바 트리도 다시 읽게 한다.
  const anyLoading = !!status?.schemas.some((s) => s.loading);
  const wasLoading = useRef(false);
  useEffect(() => {
    if (wasLoading.current && !anyLoading) onChanged();
    wasLoading.current = anyLoading;
    if (!isOpen || !anyLoading) return;
    const timer = window.setTimeout(loadStatus, 1000);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen, anyLoading, status, loadStatus]);

  useEffect(() => {
    if (!isOpen) return;
    const onKey =(e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [isOpen, onClose]);

  if (!isOpen || !connection) return null;

  const withBusy = async (key: string, fn: () => Promise<void>) => {
    setBusy((b) => ({ ...b, [key]: true }));
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy((b) => ({ ...b, [key]: false }));
    }
  };

  const configured = status?.configured ?? connection.cache_schemas ?? [];
  const norm = (s: string) => (kind === 'oracle' ? s.trim().toUpperCase() : s.trim());

  const refresh = (schemas?: string[]) =>
    withBusy(schemas?.join(',') ?? '*', async () => {
      setStatus(await call('/api/cache/refresh', schemas ? { schemas } : {}));
      onChanged();
    });

  const clear = (schemas?: string[]) =>
    withBusy(schemas?.join(',') ?? '*', async () => {
      if (
        !schemas &&
        !(await message.confirm({
          message: status?.shared_cache ? t('cache.confirmClearShared', { name: status.shared_cache }) : t('cache.confirmClear'),
          danger: true,
        }))
      )
        return;
      setStatus(await call('/api/cache/clear', schemas ? { schemas } : {}));
      onChanged();
    });

  const saveList = async (list: string[]) => {
    const err = await onSaveSchemas(list);
    if (err) throw new Error(err);
  };

  const addSchemas = (names: string[]) =>
    withBusy('add', async () => {
      const toAdd = names.map(norm).filter((n) => n && !configured.some((c) => norm(c) === n));
      if (toAdd.length === 0) return;
      await saveList([...configured, ...toAdd]);
      // 추가한 스키마는 바로 적재한다
      setStatus(await call('/api/cache/refresh', { schemas: toAdd }));
      setNewName('');
      onChanged();
    });

  const removeSchema = (name: string) =>
    withBusy(`rm:${name}`, async () => {
      await saveList(configured.filter((c) => norm(c) !== norm(name)));
      await loadStatus();
      onChanged();
    });

  const browse = () =>
    withBusy('browse', async () => {
      setBrowsing(true);
      const data: { schemas: string[]; error: string | null } = await call('/api/cache/schemas');
      if (data.error) throw new Error(data.error);
      setAvailable(data.schemas);
      setBrowsing(false);
    });

  const anyBusy = Object.values(busy).some(Boolean);
  const fmt = (ms: number) => (ms > 0 ? new Date(ms).toLocaleString() : t('cache.never'));

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-3xl max-h-full shadow-2xl overflow-hidden text-xs text-jb-text flex flex-col">
        <div className="flex items-center justify-between px-4 py-2.5 border-b border-jb-border bg-jb-header shrink-0">
          <div className="min-w-0">
            <h3 className="text-sm font-semibold">{t('cache.title')}</h3>
            <div className="text-[10px] text-jb-muted truncate">
              {connection.name} · {connection.connection_url.replace(/\/\/([^:@/]+):[^@]*@/, '//$1:***@')}
            </div>
          </div>
          <button onClick={onClose} title={t('common.close')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-4 overflow-y-auto">
          {/* 캐시 영역: 공용이면 함께 쓰는 접속 안내 */}
          {status?.shared_cache ? (
            <div className="px-2 py-1.5 rounded border border-sky-500/40 bg-sky-500/10 text-sky-300 leading-relaxed">
              {t('cache.sharedNote', { name: status.shared_cache })}
            </div>
          ) : (
            <div className="text-[10px] text-jb-muted">{t('cache.localNote')}</div>
          )}

          {/* 대상 스키마 지정 */}
          <div className="space-y-2">
            <div className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('cache.targets')}</div>
            <div className="flex flex-wrap gap-1.5">
              {configured.map((name) => (
                <span key={name} className="flex items-center space-x-1 px-2 py-0.5 rounded-full border border-jb-accent/60 text-jb-accent font-mono">
                  <span>{norm(name)}</span>
                  <button
                    title={t('cache.remove')}
                    onClick={() => removeSchema(name)}
                    disabled={anyBusy}
                    className="hover:text-jb-error disabled:opacity-40"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </span>
              ))}
              {configured.length === 0 && <span className="text-jb-muted">{t('cache.autoNote')}</span>}
            </div>

            <div className="flex items-center space-x-2">
              <input
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && newName.trim()) addSchemas(newName.split(/[\s,;]+/));
                }}
                placeholder={t('cache.addPlaceholder')}
                className={`${inputCls} w-56`}
              />
              <button onClick={() => addSchemas(newName.split(/[\s,;]+/))} disabled={!newName.trim() || anyBusy} className={btnCls}>
                <Plus className="w-3.5 h-3.5" />
                <span>{t('cache.add')}</span>
              </button>
              <button onClick={browse} disabled={anyBusy} className={btnCls}>
                {busy.browse ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <ListPlus className="w-3.5 h-3.5" />}
                <span>{t('cache.browse')}</span>
              </button>
            </div>

            {browsing && available && (
              <div className="p-2 border border-jb-border rounded bg-jb-bg">
                {available.length === 0 ? (
                  <span className="text-jb-muted">{t('cache.browseNone')}</span>
                ) : (
                  <div className="flex flex-wrap gap-1.5">
                    {available.map((name) => {
                      const on = configured.some((c) => norm(c) === norm(name));
                      return (
                        <button
                          key={name}
                          disabled={on || anyBusy}
                          onClick={() => addSchemas([name])}
                          className={`px-2 py-0.5 rounded border font-mono ${
                            on ? 'border-jb-accent/40 text-jb-accent/60' : 'border-jb-border text-jb-text hover:bg-jb-hover'
                          }`}
                        >
                          {name}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            )}
          </div>

          {/* 캐시 오브젝트 목록 */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <div className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('cache.objects')}</div>
              <div className="flex items-center space-x-1.5">
                <button onClick={() => refresh()} disabled={anyBusy || !status?.schemas.length} className={btnCls}>
                  {busy['*'] ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <RefreshCw className="w-3.5 h-3.5" />}
                  <span>{t('cache.refreshAll')}</span>
                </button>
                <button onClick={() => clear()} disabled={anyBusy || !status?.schemas.length} className={btnCls}>
                  <Trash2 className="w-3.5 h-3.5" />
                  <span>{t('cache.clearAll')}</span>
                </button>
              </div>
            </div>

            <div className="border border-jb-border rounded overflow-hidden">
              <table className="w-full text-left">
                <thead className="bg-jb-header text-jb-muted text-[10px] uppercase tracking-wider">
                  <tr>
                    <th className="px-2 py-1.5">{t('cache.colSchema')}</th>
                    <th className="px-2 py-1.5 text-right">{t('cache.colTables')}</th>
                    <th className="px-2 py-1.5 text-right">{t('cache.colViews')}</th>
                    <th className="px-2 py-1.5 text-right">{t('cache.colRoutines')}</th>
                    <th className="px-2 py-1.5 text-right">{t('cache.colSynonyms')}</th>
                    <th className="px-2 py-1.5 text-right">{t('cache.colSequences')}</th>
                    <th className="px-2 py-1.5 text-right">{t('cache.colColumns')}</th>
                    <th className="px-2 py-1.5">{t('cache.colUpdated')}</th>
                    <th className="px-2 py-1.5">{t('cache.colStatus')}</th>
                    <th className="px-2 py-1.5" />
                  </tr>
                </thead>
                <tbody className="divide-y divide-jb-border font-mono">
                  {(status?.schemas ?? []).map((s) => {
                    const working = busy[s.name] || s.loading;
                    const noObjects = s.tables + s.views + (s.routines ?? 0) + (s.synonyms ?? 0) + (s.sequences ?? 0) === 0;
                    return (
                      <tr key={s.name}>
                        <td className="px-2 py-1.5 font-semibold">{s.name}</td>
                        <td className="px-2 py-1.5 text-right">{s.tables}</td>
                        <td className="px-2 py-1.5 text-right">{s.views}</td>
                        <td className="px-2 py-1.5 text-right">{s.routines ?? 0}</td>
                        <td className="px-2 py-1.5 text-right">{s.synonyms ?? 0}</td>
                        <td className="px-2 py-1.5 text-right">{s.sequences ?? 0}</td>
                        <td className="px-2 py-1.5 text-right">{s.columns}</td>
                        <td className="px-2 py-1.5 text-jb-muted">{fmt(s.loaded_at_ms)}</td>
                        <td className="px-2 py-1.5">
                          {working ? (
                            <span className="flex items-center space-x-1 text-jb-muted">
                              <Loader2 className="w-3 h-3 animate-spin" />
                              <span>{t('cache.statusLoading')}</span>
                            </span>
                          ) : s.error ? (
                            <span className="flex items-center space-x-1 text-jb-error" title={localizeServerNote(s.error, t)}>
                              <AlertCircle className="w-3 h-3 shrink-0" />
                              <span className="truncate max-w-[140px]">{t('cache.statusError')}</span>
                            </span>
                          ) : s.cached ? (
                            <span
                              className={`flex items-center space-x-1 ${noObjects ? 'text-jb-warn' : 'text-jb-success'}`}
                              title={noObjects ? t('cache.noteEmptySchema') : undefined}
                            >
                              <CheckCircle2 className="w-3 h-3" />
                              <span>{noObjects ? t('cache.statusNoObjects') : t('cache.statusReady')}</span>
                            </span>
                          ) : (
                            <span className="text-jb-muted">{t('cache.statusEmpty')}</span>
                          )}
                        </td>
                        <td className="px-2 py-1.5">
                          <div className="flex items-center justify-end space-x-1">
                            <button title={t('cache.refresh')} onClick={() => refresh([s.name])} disabled={anyBusy} className="p-1 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-text disabled:opacity-40">
                              <RefreshCw className="w-3.5 h-3.5" />
                            </button>
                            <button title={t('cache.clear')} onClick={() => clear([s.name])} disabled={anyBusy || !s.cached} className="p-1 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-error disabled:opacity-40">
                              <Trash2 className="w-3.5 h-3.5" />
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                  {(status?.schemas.length ?? 0) === 0 && (
                    <tr>
                      <td colSpan={10} className="px-2 py-3 text-center text-jb-muted font-sans">
                        {t('cache.empty')}
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
            <p className="text-[11px] text-jb-muted leading-relaxed">{t('cache.hint')}</p>
          </div>

          {error && <div className="text-jb-error bg-jb-error/10 border border-jb-error/30 rounded px-2 py-1.5 break-words">{localizeServerNote(error, t)}</div>}
        </div>
      </div>
    </div>
  );
};
