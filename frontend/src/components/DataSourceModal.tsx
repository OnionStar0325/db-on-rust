import React, { useEffect, useState } from 'react';
import { X, Plus, Trash2, Copy, Link2, PlugZap, CheckCircle2, AlertCircle, Eye, EyeOff, Database } from 'lucide-react';
import { ConnectionProfile } from '../types';
import { useI18n, MessageKey } from '../i18n';

/**
 * Beekeeper Studio 스타일 접속 관리자:
 * 좌측 저장된 접속 목록 + 우측 (Connection Type → Host/Port → SSL → User/Password → Default DB → Save 영역)
 */

export interface DataSourceInput {
  name: string;
  level: string;
  connection_url: string;
  read_only: boolean;
  cache_schemas: string[];
}

type DbType = 'postgres' | 'mysql' | 'mssql' | 'sqlite' | 'oracle';

const DB_TYPES: { kind: DbType; label: string; port: string; color: string }[] = [
  { kind: 'postgres', label: 'PostgreSQL', port: '5432', color: '#336791' },
  { kind: 'mysql', label: 'MySQL', port: '3306', color: '#E48E00' },
  { kind: 'mssql', label: 'SQL Server', port: '1433', color: '#CC2927' },
  { kind: 'sqlite', label: 'SQLite', port: '', color: '#0F80CC' },
  { kind: 'oracle', label: 'Oracle', port: '1521', color: '#F80000' },
];

const LEVELS: { value: string; color: string }[] = [
  { value: 'local', color: '#9E9E9E' },
  { value: 'development', color: '#4CAF50' },
  { value: 'staging', color: '#FFB300' },
  { value: 'production', color: '#E53935' },
];

interface FormState {
  type: DbType;
  mode: 'fields' | 'url';
  host: string;
  port: string;
  user: string;
  password: string;
  database: string;
  filePath: string;
  ssl: boolean;
  url: string;
  name: string;
  level: string;
  readOnly: boolean;
  /** 캐시 대상 스키마 (쉼표 구분 입력) */
  cacheSchemas: string;
}

const emptyForm = (type: DbType = 'postgres'): FormState => ({
  type,
  mode: 'fields',
  host: 'localhost',
  port: DB_TYPES.find((t) => t.kind === type)!.port,
  user: '',
  password: '',
  database: '',
  filePath: 'data/my.db',
  ssl: false,
  url: '',
  name: '',
  level: 'local',
  readOnly: false,
  cacheSchemas: '',
});

export const detectType = (url: string): DbType =>
  (DB_TYPES.find((t) => url.startsWith(t.kind))?.kind ?? 'mssql') as DbType;

export const buildUrl = (f: FormState): string => {
  if (f.mode === 'url') return f.url.trim();
  if (f.type === 'sqlite') return `sqlite://${f.filePath.trim()}`;
  const auth = f.user ? `${encodeURIComponent(f.user)}${f.password ? ':' + encodeURIComponent(f.password) : ''}@` : '';
  const port = f.port ? `:${f.port}` : '';
  const db = f.database ? `/${f.database}` : '';
  const ssl = f.ssl ? '?sslmode=require' : '';
  return `${f.type}://${auth}${f.host.trim()}${port}${db}${ssl}`;
};

/** 저장된 URL을 필드로 역파싱 (실패 시 URL 모드로 폴백) */
const parseUrl = (url: string): Partial<FormState> => {
  const type = detectType(url);
  if (type === 'sqlite') return { type, filePath: url.replace(/^sqlite:(\/\/)?/, '') };
  const m = url.match(/^[a-z]+:\/\/(?:([^:@/]*)(?::([^@/]*))?@)?([^:/?]+)(?::(\d+))?(?:\/([^?]*))?(\?.*)?$/i);
  if (!m) return { type, mode: 'url', url };
  return {
    type,
    user: m[1] ? decodeURIComponent(m[1]) : '',
    password: m[2] ? decodeURIComponent(m[2]) : '',
    host: m[3],
    port: m[4] ?? '',
    database: m[5] ?? '',
    ssl: /sslmode=require/.test(m[6] ?? ''),
  };
};

const formFromProfile = (p: ConnectionProfile): FormState => {
  const lv = p.environment.level;
  return {
    ...emptyForm(detectType(p.connection_url)),
    ...parseUrl(p.connection_url),
    url: p.connection_url,
    name: p.name,
    level: typeof lv === 'string' ? lv : lv.custom,
    readOnly: p.read_only,
    cacheSchemas: (p.cache_schemas ?? []).join(', '),
  };
};

interface Props {
  isOpen: boolean;
  connections: ConnectionProfile[];
  /** 처음 선택할 접속 (null이면 신규) */
  initial: ConnectionProfile | null;
  onClose: () => void;
  /** id가 null이면 생성. 성공 시 저장된 프로필, 실패 시 문자열 에러 */
  onSave: (input: DataSourceInput, id: string | null) => Promise<ConnectionProfile | string>;
  onDelete: (id: string) => Promise<void>;
  onTest: (type: DbType, url: string) => Promise<string | null>;
  onConnect: (profile: ConnectionProfile) => void;
}

const inputCls =
  'w-full bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono disabled:opacity-50';
const labelCls = 'block mb-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider';

export const DataSourceModal: React.FC<Props> = ({
  isOpen, connections, initial, onClose, onSave, onDelete, onTest, onConnect,
}) => {
  const { t } = useI18n();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [form, setForm] = useState<FormState>(emptyForm());
  const [showPw, setShowPw] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const select = (p: ConnectionProfile | null) => {
    setSelectedId(p?.id ?? null);
    setForm(p ? formFromProfile(p) : emptyForm());
    setMsg(null);
    setShowPw(false);
  };

  useEffect(() => {
    if (isOpen) select(initial);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen, initial]);

  if (!isOpen) return null;

  const set = <K extends keyof FormState>(k: K, v: FormState[K]) => setForm((f) => ({ ...f, [k]: v }));

  const changeType = (type: DbType) =>
    setForm((f) => ({ ...f, type, port: DB_TYPES.find((t) => t.kind === type)!.port }));

  const url = buildUrl(form);
  const typeInfo = DB_TYPES.find((t) => t.kind === form.type)!;

  const toInput = (): DataSourceInput => ({
    name: form.name.trim() || `${typeInfo.label} @ ${form.type === 'sqlite' ? form.filePath : form.host}`,
    level: form.level,
    connection_url: url,
    read_only: form.readOnly,
    cache_schemas: form.cacheSchemas.split(/[\s,;]+/).map((s) => s.trim()).filter(Boolean),
  });

  const validate = (): string | null => {
    if (form.mode === 'url') return url ? null : t('ds.errUrl');
    if (form.type === 'sqlite') return form.filePath.trim() ? null : t('ds.errFile');
    return form.host.trim() ? null : t('ds.errHost');
  };

  const run = async (fn: () => Promise<void>) => {
    const v = validate();
    if (v) return setMsg({ ok: false, text: v });
    setBusy(true);
    setMsg(null);
    try { await fn(); } finally { setBusy(false); }
  };

  const handleTest = () =>
    run(async () => {
      const err = await onTest(form.mode === 'url' ? detectType(url) : form.type, url);
      setMsg(err ? { ok: false, text: err } : { ok: true, text: t('ds.testOk') });
    });

  const handleSave = (thenConnect: boolean) =>
    run(async () => {
      const res = await onSave(toInput(), selectedId);
      if (typeof res === 'string') return setMsg({ ok: false, text: res });
      setSelectedId(res.id);
      if (thenConnect) {
        onConnect(res);
        onClose();
      } else {
        setMsg({ ok: true, text: t('ds.saveOk') });
      }
    });

  const handleDuplicate = async (p: ConnectionProfile) => {
    const res = await onSave(
      { name: `${p.name} ${t('ds.copySuffix')}`, level: typeof p.environment.level === 'string' ? p.environment.level : p.environment.level.custom, connection_url: p.connection_url, read_only: p.read_only, cache_schemas: p.cache_schemas ?? [] },
      null,
    );
    if (typeof res !== 'string') select(res);
  };

  const handleDelete = async (p: ConnectionProfile) => {
    if (!window.confirm(t('ds.confirmDelete', { name: p.name }))) return;
    await onDelete(p.id);
    if (selectedId === p.id) select(null);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-4xl h-[600px] max-h-full shadow-2xl overflow-hidden text-xs text-jb-text flex flex-col">
        <div className="flex items-center justify-between px-4 py-2.5 border-b border-jb-border bg-jb-header shrink-0">
          <h3 className="text-sm font-semibold">{t('ds.title')}</h3>
          <button onClick={onClose} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex-1 flex min-h-0">
          {/* 좌측: 저장된 접속 목록 */}
          <div className="w-60 shrink-0 border-r border-jb-border flex flex-col bg-jb-bg">
            <div className="p-2 border-b border-jb-border">
              <button
                onClick={() => select(null)}
                className="w-full flex items-center justify-center space-x-1 py-1.5 rounded bg-jb-accent text-white font-semibold hover:opacity-90"
              >
                <Plus className="w-3.5 h-3.5" />
                <span>{t('ds.new')}</span>
              </button>
            </div>
            <div className="flex-1 overflow-y-auto p-1 space-y-0.5">
              <div className="px-2 py-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider">
                {t('ds.saved')}
              </div>
              {connections.map((c) => {
                const dbt = DB_TYPES.find((x) => x.kind === detectType(c.connection_url))!;
                return (
                  <div
                    key={c.id}
                    onClick={() => select(c)}
                    className={`group flex items-center justify-between px-2 py-1.5 rounded cursor-pointer border-l-2 ${
                      selectedId === c.id ? 'bg-jb-hover' : 'hover:bg-jb-hover/60'
                    }`}
                    style={{ borderLeftColor: c.environment.primary_color }}
                  >
                    <div className="min-w-0">
                      <div className="truncate font-semibold">{c.name}</div>
                      <div className="truncate text-[10px] text-jb-muted">{dbt.label}</div>
                    </div>
                    <div className="hidden group-hover:flex items-center text-jb-muted">
                      <button title={t('ds.duplicate')} onClick={(e) => { e.stopPropagation(); handleDuplicate(c); }} className="p-1 hover:text-jb-text">
                        <Copy className="w-3 h-3" />
                      </button>
                      <button title={t('ds.delete')} onClick={(e) => { e.stopPropagation(); handleDelete(c); }} className="p-1 hover:text-red-400">
                        <Trash2 className="w-3 h-3" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          {/* 우측: 접속 폼 */}
          <div className="flex-1 min-w-0 flex flex-col">
            <div className="flex-1 overflow-y-auto p-4 space-y-4">
              <div className="flex items-center justify-between">
                <h4 className="text-sm font-semibold">{selectedId ? t('ds.edit') : t('ds.create')}</h4>
                <button
                  onClick={() => set('mode', form.mode === 'url' ? 'fields' : 'url')}
                  className="flex items-center space-x-1 px-2 py-1 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover"
                >
                  <Link2 className="w-3.5 h-3.5" />
                  <span>{form.mode === 'url' ? t('ds.useFields') : t('ds.importUrl')}</span>
                </button>
              </div>

              {/* Connection Type */}
              <div>
                <label className={labelCls}>{t('ds.type')}</label>
                <div className="grid grid-cols-5 gap-1.5">
                  {DB_TYPES.map((dt) => {
                    const active = (form.mode === 'url' ? detectType(url) : form.type) === dt.kind;
                    return (
                      <button
                        key={dt.kind}
                        type="button"
                        disabled={form.mode === 'url'}
                        onClick={() => changeType(dt.kind)}
                        className={`flex flex-col items-center py-2 rounded border text-[11px] ${
                          active ? 'border-jb-accent bg-jb-hover text-jb-text' : 'border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover'
                        } disabled:cursor-default`}
                      >
                        <Database className="w-4 h-4 mb-1" style={{ color: dt.color }} />
                        {dt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              {form.mode === 'url' ? (
                <div>
                  <label className={labelCls}>{t('ds.url')}</label>
                  <input
                    value={form.url}
                    onChange={(e) => set('url', e.target.value)}
                    className={inputCls}
                    placeholder="postgres://user:pass@host:5432/db"
                  />
                </div>
              ) : form.type === 'sqlite' ? (
                <div>
                  <label className={labelCls}>{t('ds.file')}</label>
                  <input value={form.filePath} onChange={(e) => set('filePath', e.target.value)} className={inputCls} placeholder="data/my.db" />
                </div>
              ) : (
                <>
                  <div className="grid grid-cols-12 gap-3">
                    <div className="col-span-9">
                      <label className={labelCls}>{t('ds.host')}</label>
                      <input value={form.host} onChange={(e) => set('host', e.target.value)} className={inputCls} />
                    </div>
                    <div className="col-span-3">
                      <label className={labelCls}>{t('ds.port')}</label>
                      <input type="number" value={form.port} onChange={(e) => set('port', e.target.value)} className={inputCls} />
                    </div>
                  </div>

                  <label className="flex items-center space-x-1.5 cursor-pointer w-fit">
                    <input type="checkbox" checked={form.ssl} onChange={(e) => set('ssl', e.target.checked)} />
                    <span>{t('ds.ssl')}</span>
                  </label>

                  <div className="grid grid-cols-2 gap-3">
                    <div>
                      <label className={labelCls}>{t('ds.user')}</label>
                      <input value={form.user} onChange={(e) => set('user', e.target.value)} className={inputCls} autoComplete="off" />
                    </div>
                    <div>
                      <label className={labelCls}>{t('ds.password')}</label>
                      <div className="relative">
                        <input
                          type={showPw ? 'text' : 'password'}
                          value={form.password}
                          onChange={(e) => set('password', e.target.value)}
                          className={`${inputCls} pr-7`}
                          autoComplete="new-password"
                        />
                        <button type="button" title={showPw ? t('ds.hidePassword') : t('ds.showPassword')} onClick={() => setShowPw(!showPw)} className="absolute right-1.5 top-1.5 text-jb-muted hover:text-jb-text">
                          {showPw ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
                        </button>
                      </div>
                    </div>
                  </div>

                  <div>
                    <label className={labelCls}>{t('ds.database')}</label>
                    <input value={form.database} onChange={(e) => set('database', e.target.value)} className={inputCls} />
                  </div>
                </>
              )}

              {/* Save Connection 영역 */}
              <div className="pt-3 border-t border-jb-border space-y-3">
                <div className="text-[11px] font-semibold">{t('ds.saveSection')}</div>
                <input value={form.name} onChange={(e) => set('name', e.target.value)} className={inputCls} placeholder={t('ds.name')} />
                <div>
                  <label className={labelCls}>{t('ds.cacheSchemas')}</label>
                  <input
                    value={form.cacheSchemas}
                    onChange={(e) => set('cacheSchemas', e.target.value)}
                    className={inputCls}
                    placeholder="HR, SCOTT"
                  />
                  <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.cacheSchemasHint')}</p>
                </div>
                <div className="flex items-center justify-between">
                  <div className="flex items-center space-x-1.5">
                    <span className="text-[10px] text-jb-muted uppercase tracking-wider mr-1">{t('ds.environment')}</span>
                    {LEVELS.map((l) => (
                      <button
                        key={l.value}
                        type="button"
                        title={l.value}
                        onClick={() => set('level', l.value)}
                        className={`px-2 py-0.5 rounded-full border text-[10px] font-semibold ${form.level === l.value ? 'text-white' : 'text-jb-muted'}`}
                        style={{
                          borderColor: l.color,
                          backgroundColor: form.level === l.value ? l.color : 'transparent',
                        }}
                      >
                        {t(`env.${l.value}` as MessageKey)}
                      </button>
                    ))}
                  </div>
                  <label className="flex items-center space-x-1.5 cursor-pointer">
                    <input type="checkbox" checked={form.readOnly} onChange={(e) => set('readOnly', e.target.checked)} />
                    <span>{t('ds.readOnly')}</span>
                  </label>
                </div>
              </div>
            </div>

            {/* 하단 액션 */}
            <div className="shrink-0 border-t border-jb-border bg-jb-header px-4 py-2.5 flex items-center justify-between">
              <div className="min-w-0 mr-3 truncate">
                {msg && (
                  <span className={`flex items-center space-x-1 ${msg.ok ? 'text-green-400' : 'text-red-400'}`} title={msg.text}>
                    {msg.ok ? <CheckCircle2 className="w-3.5 h-3.5 shrink-0" /> : <AlertCircle className="w-3.5 h-3.5 shrink-0" />}
                    <span className="truncate">{msg.text}</span>
                  </span>
                )}
              </div>
              <div className="flex space-x-2 shrink-0">
                <button onClick={handleTest} disabled={busy} className="flex items-center space-x-1 px-3 py-1.5 rounded border border-jb-border hover:bg-jb-hover disabled:opacity-50">
                  <PlugZap className="w-3.5 h-3.5" />
                  <span>{t('ds.test')}</span>
                </button>
                <button onClick={() => handleSave(false)} disabled={busy} className="px-3 py-1.5 rounded border border-jb-border hover:bg-jb-hover disabled:opacity-50">
                  {t('ds.save')}
                </button>
                <button onClick={() => handleSave(true)} disabled={busy} className="px-3 py-1.5 rounded bg-jb-accent text-white font-semibold hover:opacity-90 disabled:opacity-50">
                  {t('ds.connect')}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
