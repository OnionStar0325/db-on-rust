import React, { useEffect, useRef, useState } from 'react';
import { AlertCircle, Loader2, RefreshCw, Search, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { postJson } from '../utils/api';
import { localizeServerNote } from '../utils/serverNotes';

interface SchemaPickerProps {
  /** 접속 URL (저장된 접속은 비밀번호 없는 URL 이어도 서버가 저장된 비밀번호를 붙인다). null 이면 닫힘 */
  connectionUrl: string | null;
  kind: string;
  /** 지금 입력란에 있는 스키마 (미리 체크) */
  selected: string[];
  onApply: (schemas: string[]) => void;
  onClose: () => void;
}

/**
 * 접속별로 마지막에 읽은 스키마 목록 (앱을 닫을 때까지). 같은 접속으로 다시 열면 다시 읽지 않고 바로 보여 주고,
 * 새로 고침 버튼을 눌렀을 때만 다시 읽는다. 실패한 결과는 담지 않는다
 */
const listCache = new Map<string, string[]>();

/**
 * 캐시 대상 스키마 고르기: 접속해서 볼 수 있는 스키마(계정) 목록을 읽어 체크박스로 고른다.
 * 목록에 없지만 입력란에 있던 이름은 그대로 체크된 채 목록 끝에 남긴다 (지우지 않는다).
 */
export const SchemaPicker: React.FC<SchemaPickerProps> = ({ connectionUrl, kind, selected, onApply, onClose }) => {
  const { t } = useI18n();
  const [names, setNames] = useState<string[]>([]);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  /** 열 때 입력란에 있던 이름 (DB 목록에 없어도 체크를 풀었다 다시 걸 수 있게 목록에 남긴다) */
  const [initial, setInitial] = useState<string[]>([]);
  const [filter, setFilter] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  // Oracle 은 이름을 대문자로 비교한다 (서버 캐시와 같은 규칙)
  const norm = (s: string) => (kind === 'oracle' ? s.trim().toUpperCase() : s.trim());

  const cacheKey = connectionUrl ? `${kind}
${connectionUrl}` : null;
  /** 지금 보여 줄 접속. 다른 접속으로 다시 열린 뒤 도착한 이전 응답은 버린다 */
  const activeKey = useRef<string | null>(null);
  activeKey.current = cacheKey;

  const load = async () => {
    if (!connectionUrl || !cacheKey) return;
    const key = cacheKey;
    setLoading(true);
    setError(null);
    try {
      const res = await postJson('/api/cache/schemas', { kind, connection_url: connectionUrl });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = (await res.json()) as { schemas: string[]; error: string | null };
      if (data.error) throw new Error(data.error);
      listCache.set(key, data.schemas);
      if (activeKey.current === key) setNames(data.schemas);
    } catch (e) {
      if (activeKey.current !== key) return;
      setError(e instanceof Error ? e.message : String(e));
      setNames([]);
    } finally {
      if (activeKey.current === key) setLoading(false);
    }
  };

  useEffect(() => {
    if (!connectionUrl) return;
    const start = selected.map(norm).filter(Boolean);
    setInitial(start);
    setChecked(new Set(start));
    setFilter('');
    setError(null);
    // 같은 접속으로 다시 열면 지난 결과를 바로 보여 준다. 처음 여는 접속은 이전 접속의 목록을 비우고 읽는다
    const cached = cacheKey ? listCache.get(cacheKey) : undefined;
    if (cached) {
      setNames(cached);
      setLoading(false);
    } else {
      setNames([]);
      void load();
    }
    requestAnimationFrame(() => filterRef.current?.focus());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cacheKey]);

  // Esc 로 닫기: 접속 관리 창의 Esc 처리보다 먼저 받는다
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (!connectionUrl) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      closeRef.current();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [connectionUrl]);

  if (!connectionUrl) return null;

  // DB 에서 읽은 목록 + 입력란에만 있던 이름
  const listed = new Set(names.map(norm));
  const extra = [...initial, ...checked].filter((c, i, arr) => !listed.has(c) && arr.indexOf(c) === i);
  const all = [...names, ...extra];
  const words = filter.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const visible = all.filter((n) => words.every((w) => n.toLowerCase().includes(w)));
  const toggle = (name: string) =>
    setChecked((prev) => {
      const next = new Set(prev);
      const k = norm(name);
      if (next.has(k)) next.delete(k);
      else next.add(k);
      return next;
    });
  const setVisible = (on: boolean) =>
    setChecked((prev) => {
      const next = new Set(prev);
      visible.forEach((n) => (on ? next.add(norm(n)) : next.delete(norm(n))));
      return next;
    });
  // 고른 순서가 아니라 목록 순서로 넣는다
  const result = all.map(norm).filter((n, i, arr) => checked.has(n) && arr.indexOf(n) === i);

  const btnCls = 'px-2 py-1 rounded border border-jb-border hover:bg-jb-hover disabled:opacity-50';

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 p-4" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="schema-picker-title"
        data-schema-picker
        className="w-full max-w-sm max-h-[80vh] flex flex-col bg-jb-panel border border-jb-border rounded-lg shadow-2xl overflow-hidden text-xs text-jb-text animate-[msgIn_120ms_ease-out]"
      >
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border">
          <h3 id="schema-picker-title" className="text-sm font-semibold truncate">{t('ds.pickSchemasTitle')}</h3>
          <button type="button" onClick={onClose} title={t('common.close')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="px-4 pt-3 pb-2 space-y-2">
          <div className="relative">
            <Search className="w-3.5 h-3.5 absolute left-2 top-2 text-jb-muted" />
            <input
              ref={filterRef}
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={t('ds.pickSchemasFilter')}
              className="w-full pl-7 pr-2 py-1.5 bg-jb-bg border border-jb-border rounded focus:outline-none focus:border-jb-accent"
              spellCheck={false}
            />
          </div>
          <div className="flex items-center space-x-1.5">
            <button type="button" className={btnCls} disabled={loading || visible.length === 0} onClick={() => setVisible(true)}>{t('ds.pickSchemasAll')}</button>
            <button type="button" className={btnCls} disabled={loading || visible.length === 0} onClick={() => setVisible(false)}>{t('ds.pickSchemasNone')}</button>
            <span className="flex-1" />
            <button type="button" className={`${btnCls} flex items-center space-x-1`} disabled={loading} onClick={() => void load()} title={t('ds.pickSchemasReload')}>
              <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
            </button>
          </div>
        </div>

        <div className="flex-1 min-h-[8rem] overflow-auto px-2 pb-2" data-testid="schema-picker-list">
          {loading && names.length === 0 ? (
            <div className="flex items-center justify-center space-x-2 py-8 text-jb-muted">
              <Loader2 className="w-4 h-4 animate-spin" />
              <span>{t('ds.pickSchemasLoading')}</span>
            </div>
          ) : (
            <>
              {error && (
                <div role="alert" className="flex items-start space-x-1.5 mx-2 my-2 text-jb-error">
                  <AlertCircle className="w-3.5 h-3.5 shrink-0 mt-px" />
                  <div className="break-words select-text text-jb-text">{localizeServerNote(error, t)}</div>
                </div>
              )}
              {!error && all.length === 0 && <div className="py-8 text-center text-jb-muted">{t('cache.browseNone')}</div>}
              {visible.map((n) => (
                <label key={n} className="flex items-center space-x-2 px-2 py-1 rounded hover:bg-jb-hover cursor-pointer">
                  <input type="checkbox" checked={checked.has(norm(n))} onChange={() => toggle(n)} />
                  <span className="font-mono truncate">{n}</span>
                  {!listed.has(norm(n)) && <span className="text-[10px] text-jb-muted">{t('ds.pickSchemasNotFound')}</span>}
                </label>
              ))}
            </>
          )}
        </div>

        <div className="flex items-center space-x-2 px-4 py-3 border-t border-jb-border">
          <span className="flex-1 text-[11px] text-jb-muted">{t('ds.pickSchemasCount', { n: result.length })}</span>
          <button type="button" onClick={onClose} className="px-3 py-1.5 rounded border border-jb-border hover:bg-jb-hover">{t('common.cancel')}</button>
          <button
            type="button"
            onClick={() => onApply(result)}
            className="px-4 py-1.5 rounded bg-jb-accent text-white font-semibold hover:brightness-110"
            data-testid="schema-picker-apply"
          >
            {t('common.ok')}
          </button>
        </div>
      </div>
    </div>
  );
};
