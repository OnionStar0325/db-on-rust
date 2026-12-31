import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useMessage } from './MessageDialog';
import { FolderOpen, Download, Upload, Trash2, AlertCircle, CheckCircle2, ShieldCheck } from 'lucide-react';
import { useI18n, TFunction } from '../i18n';
import { postJson } from '../utils/api';
import { trackWork } from '../utils/activeWork';
import { deniedText, readDenied } from '../utils/passwordAccess';
import { localizeServerNote } from '../utils/serverNotes';

interface CacheFileView {
  connection_id: string;
  connection_name: string | null;
  path: string;
  size_bytes: number;
  saved_at_ms: number;
  schemas: number;
  tables: number;
}

interface StorageInfo {
  persist: boolean;
  desktop: boolean;
  /** 비밀번호를 포함해 내보낼 수 있는지 (계정을 확인할 수 있는 데스크톱 앱만) */
  password_export: boolean;
  data_dir: string;
  connections_file: string | null;
  cache_dir: string | null;
  secret_store: string | null;
  warnings: string[];
  cache_files: CacheFileView[];
}

interface Props {
  /** 접속 목록이 바뀌었을 때 (가져오기) */
  onConnectionsChanged: () => void;
  /** 캐시가 지워졌을 때 (트리 다시 읽기) */
  onCacheChanged: () => void;
}

const btnCls =
  'flex items-center space-x-1 px-2.5 py-1.5 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover disabled:opacity-40';
const sectionTitle = 'text-[10px] text-jb-muted font-semibold uppercase tracking-wider mb-2';

const formatSize = (bytes: number) => (bytes < 1024 ? `${bytes} B` : bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`);

async function api<T>(path: string, body?: unknown, method?: string): Promise<T> {
  const res = await fetch(path, {
    method: method ?? (body === undefined ? 'GET' : 'POST'),
    headers: { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  const text = await res.text();
  return (text ? JSON.parse(text) : null) as T;
}

/** 내보내기 요청. 비밀번호를 포함하면 서버가 OS 확인 창을 띄우고, 거절하면 이유를 안내 문구로 던진다 */
async function exportApi<T>(path: string, body: { include_passwords: boolean; lang: string }, t: TFunction): Promise<T> {
  const res = await postJson(path, body);
  if (!res.ok) throw new Error(deniedText(t, await readDenied(res)));
  return (await res.json()) as T;
}

export const StorageTab: React.FC<Props> = ({ onConnectionsChanged, onCacheChanged }) => {
  const { t, lang } = useI18n();
  const confirmDialog = useMessage();
  const [info, setInfo] = useState<StorageInfo | null>(null);
  const [includePasswords, setIncludePasswords] = useState(false);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [exportedPath, setExportedPath] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  const load = useCallback(async () => {
    try {
      setInfo(await api<StorageInfo>('/api/storage/info'));
    } catch (e) {
      setMessage({ ok: false, text: localizeServerNote(String(e), t) });
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const run = async (fn: () => Promise<void>) => {
    setMessage(null);
    try {
      await fn();
    } catch (e) {
      setMessage({ ok: false, text: localizeServerNote(e instanceof Error ? e.message : String(e), t) });
    }
  };

  const doExport = () =>
    run(async () => {
      if (includePasswords && !(await confirmDialog.confirm({ message: t('storage.confirmPasswords') }))) return;
      if (info?.desktop) {
        // 데스크톱: 다운로드 폴더에 직접 저장
        const r = await trackWork(
          { kind: 'export', name: t('storage.colConnection') },
          exportApi<{ path: string }>('/api/connections/export-file', { include_passwords: includePasswords, lang }, t),
        );
        setExportedPath(r.path);
        setMessage({ ok: true, text: t('storage.exported', { path: r.path }) });
      } else {
        const data = await exportApi<unknown>('/api/connections/export', { include_passwords: includePasswords, lang }, t);
        const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `dbtool-connections-${new Date().toISOString().slice(0, 10)}.json`;
        a.click();
        URL.revokeObjectURL(url);
      }
    });

  const doImport = (file: File) =>
    run(async () => {
      let data: unknown;
      try {
        data = JSON.parse(await file.text());
      } catch {
        throw new Error(t('storage.importInvalid'));
      }
      const r = await trackWork(
        { kind: 'import', name: file.name },
        api<{ created: number; skipped: number; errors: string[] }>('/api/connections/import', { data }),
      );
      setMessage({
        ok: r.errors.length === 0,
        text: t('storage.imported', { created: r.created, skipped: r.skipped }) + (r.errors.length ? ` — ${r.errors.map((e) => localizeServerNote(e, t)).join('; ')}` : ''),
      });
      onConnectionsChanged();
      load();
    });

  const deleteCache = (connectionId?: string) =>
    run(async () => {
      if (!connectionId && !(await confirmDialog.confirm({ message: t('storage.confirmDeleteAll'), danger: true }))) return;
      await api('/api/storage/cache/delete', connectionId ? { connection_id: connectionId } : {});
      onCacheChanged();
      load();
    });

  if (!info) return <div className="p-4 text-jb-muted">{message?.text ?? '…'}</div>;

  return (
    <div className="h-full overflow-y-auto p-4 space-y-5">
      {/* 저장 위치 */}
      <div>
        <div className={sectionTitle}>{t('storage.location')}</div>
        {!info.persist ? (
          <div className="flex items-start space-x-2 p-2.5 rounded border border-jb-warn/40 bg-jb-warn/10 text-jb-warn">
            <AlertCircle className="w-4 h-4 shrink-0 mt-0.5" />
            <span>{t('storage.persistOff')}</span>
          </div>
        ) : (
          <div className="space-y-1.5 font-mono text-[11px]">
            <div className="flex items-center justify-between space-x-2">
              <div className="min-w-0 space-y-1">
                <div className="truncate" title={info.data_dir}>
                  <span className="text-jb-muted font-sans">{t('storage.dataDir')}: </span>
                  {info.data_dir}
                </div>
                <div className="truncate" title={info.connections_file ?? ''}>
                  <span className="text-jb-muted font-sans">{t('storage.connectionsFile')}: </span>
                  {info.connections_file}
                </div>
                <div className="truncate" title={info.cache_dir ?? ''}>
                  <span className="text-jb-muted font-sans">{t('storage.cacheDir')}: </span>
                  {info.cache_dir}
                </div>
              </div>
              {info.desktop && (
                <button className={`${btnCls} shrink-0 font-sans`} onClick={() => run(() => api('/api/storage/open-folder', {}))}>
                  <FolderOpen className="w-3.5 h-3.5" />
                  <span>{t('storage.openFolder')}</span>
                </button>
              )}
            </div>
            <div className="flex items-center space-x-1.5 font-sans text-jb-success">
              <ShieldCheck className="w-3.5 h-3.5" />
              <span>{t('storage.secretStore')}</span>
            </div>
          </div>
        )}
        {info.warnings.map((w) => (
          <div key={w} className="mt-2 flex items-start space-x-1.5 text-jb-error break-words">
            <AlertCircle className="w-3.5 h-3.5 shrink-0 mt-0.5" />
            <span>{localizeServerNote(w, t)}</span>
          </div>
        ))}
      </div>

      {/* 내보내기 / 가져오기 */}
      <div>
        <div className={sectionTitle}>{t('storage.transfer')}</div>
        <label className={`flex items-start space-x-2 mb-2 ${info.password_export ? 'cursor-pointer' : ''}`}>
          <input type="checkbox" className="mt-0.5" disabled={!info.password_export} checked={includePasswords} onChange={(e) => setIncludePasswords(e.target.checked)} />
          <span>
            <span className="block">{t('storage.includePasswords')}</span>
            <span className="block text-[11px] text-jb-muted">{info.password_export ? t('storage.includePasswordsHint') : t('account.web')}</span>
          </span>
        </label>
        <div className="flex items-center space-x-2">
          <button className={btnCls} onClick={doExport}>
            <Download className="w-3.5 h-3.5" />
            <span>{t('storage.export')}</span>
          </button>
          <button className={btnCls} onClick={() => fileRef.current?.click()}>
            <Upload className="w-3.5 h-3.5" />
            <span>{t('storage.import')}</span>
          </button>
          {info.desktop && exportedPath && (
            <button className={btnCls} onClick={() => run(() => api('/api/storage/reveal-export', {}))}>
              <FolderOpen className="w-3.5 h-3.5" />
              <span>{t('storage.reveal')}</span>
            </button>
          )}
          <input
            ref={fileRef}
            type="file"
            accept="application/json,.json"
            className="hidden"
            onChange={(e) => {
              const f = e.target.files?.[0];
              if (f) doImport(f);
              e.target.value = '';
            }}
          />
        </div>
        <p className="mt-1.5 text-[11px] text-jb-muted">{t('storage.importHint')}</p>
      </div>

      {/* 저장된 캐시 파일 */}
      {info.persist && (
        <div>
          <div className="flex items-center justify-between mb-2">
            <div className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('storage.cacheFiles')}</div>
            <button className={btnCls} disabled={info.cache_files.length === 0} onClick={() => deleteCache()}>
              <Trash2 className="w-3.5 h-3.5" />
              <span>{t('storage.deleteAll')}</span>
            </button>
          </div>
          <div className="border border-jb-border rounded overflow-hidden">
            <table className="w-full text-left">
              <thead className="bg-jb-header text-jb-muted text-[10px] uppercase tracking-wider">
                <tr>
                  <th className="px-2 py-1.5">{t('storage.colConnection')}</th>
                  <th className="px-2 py-1.5 text-right">{t('cache.colSchema')}</th>
                  <th className="px-2 py-1.5 text-right">{t('cache.colTables')}</th>
                  <th className="px-2 py-1.5 text-right">{t('storage.colSize')}</th>
                  <th className="px-2 py-1.5">{t('storage.colSaved')}</th>
                  <th className="px-2 py-1.5" />
                </tr>
              </thead>
              <tbody className="divide-y divide-jb-border font-mono">
                {info.cache_files.map((f) => (
                  <tr key={f.connection_id} title={f.path}>
                    <td className="px-2 py-1.5 font-sans font-semibold">
                      {f.connection_name ?? <span className="text-jb-muted">{f.connection_id}</span>}
                    </td>
                    <td className="px-2 py-1.5 text-right">{f.schemas}</td>
                    <td className="px-2 py-1.5 text-right">{f.tables}</td>
                    <td className="px-2 py-1.5 text-right">{formatSize(f.size_bytes)}</td>
                    <td className="px-2 py-1.5 text-jb-muted">{f.saved_at_ms ? new Date(f.saved_at_ms).toLocaleString() : '—'}</td>
                    <td className="px-2 py-1.5 text-right">
                      <button title={t('storage.deleteFile')} onClick={() => deleteCache(f.connection_id)} className="p-1 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-error">
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </td>
                  </tr>
                ))}
                {info.cache_files.length === 0 && (
                  <tr>
                    <td colSpan={6} className="px-2 py-3 text-center text-jb-muted font-sans">
                      {t('storage.noCacheFiles')}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
          <p className="mt-1.5 text-[11px] text-jb-muted">{t('storage.cacheHint')}</p>
        </div>
      )}

      {message && (
        <div className={`flex items-start space-x-1.5 break-words ${message.ok ? 'text-jb-success' : 'text-jb-error'}`}>
          {message.ok ? <CheckCircle2 className="w-3.5 h-3.5 shrink-0 mt-0.5" /> : <AlertCircle className="w-3.5 h-3.5 shrink-0 mt-0.5" />}
          <span>{message.text}</span>
        </div>
      )}
    </div>
  );
};
