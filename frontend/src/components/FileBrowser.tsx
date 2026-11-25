import React, { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowUp, File, Folder, HardDrive, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { postJson } from '../utils/api';

/**
 * 접속 정보 입력용 파일 브라우저 (SQLite DB 파일, Oracle tnsnames.ora 위치).
 * 목록은 서버(앱을 실행하는 PC)의 폴더다 (/api/fs/list). 원격 허용 모드에서는 서버가 거부한다.
 */
interface FileBrowserProps {
  title: string;
  /** 처음 열 경로 (파일이면 그 폴더를 열고 파일을 선택해 둔다) */
  initialPath: string;
  /** 보여 줄 파일 확장자 (점 없이). "모든 파일" 을 켜면 무시 */
  exts: string[];
  /** 폴더 자체도 고를 수 있는지 (TNS 위치) */
  allowDir?: boolean;
  onPick: (path: string) => void;
  onClose: () => void;
}

interface Listing {
  path: string;
  parent: string | null;
  sep: string;
  entries: { name: string; dir: boolean; size: number | null }[];
  roots: string[];
  selected: string | null;
  truncated: boolean;
  error: string | null;
}

const formatSize = (n: number | null) =>
  n == null ? '' : n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`;

export const FileBrowser: React.FC<FileBrowserProps> = ({ title, initialPath, exts, allowDir = false, onPick, onClose }) => {
  const { t } = useI18n();
  const [listing, setListing] = useState<Listing | null>(null);
  const [pathInput, setPathInput] = useState('');
  const [selected, setSelected] = useState<string | null>(null);
  const [allFiles, setAllFiles] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  const seq = useRef(0);

  const load = useCallback(
    async (path: string | null) => {
      const my = ++seq.current;
      setLoading(true);
      try {
        const res = await postJson('/api/fs/list', { path, exts: allFiles ? [] : exts });
        if (my !== seq.current) return;
        if (!res.ok) {
          setError(res.status === 403 ? t('fs.disabled') : `HTTP ${res.status}`);
          return;
        }
        const data: Listing = await res.json();
        setListing(data);
        setPathInput(data.path);
        setSelected(data.selected);
        setError(data.error);
      } catch (e) {
        if (my === seq.current) setError(String(e));
      } finally {
        if (my === seq.current) setLoading(false);
      }
    },
    [allFiles, exts, t],
  );

  // 처음: 입력된 경로에서, "모든 파일" 을 바꾸면 지금 폴더를 다시 읽는다
  const current = useRef<string | null>(initialPath || null);
  useEffect(() => {
    load(current.current);
  }, [load]);
  useEffect(() => {
    if (listing) current.current = listing.path;
  }, [listing]);

  const join = (dir: string, name: string) => (dir.endsWith('/') || dir.endsWith('\\') ? `${dir}${name}` : `${dir}${listing?.sep ?? '/'}${name}`);
  const open = (name: string, dir: boolean) => {
    if (!listing) return;
    if (dir) load(join(listing.path, name));
    else onPick(join(listing.path, name));
  };
  const chosen = listing?.entries.find((e) => e.name === selected) ?? null;
  const pick = () => {
    if (!listing) return;
    if (chosen && !chosen.dir) onPick(join(listing.path, chosen.name));
    else if (chosen?.dir && allowDir) onPick(join(listing.path, chosen.name));
    else if (allowDir) onPick(listing.path);
  };

  // 키: Esc 닫기 (뒤의 접속 창은 닫지 않는다), ↑↓ 이동, Enter 열기/선택, Backspace 상위 폴더
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const inPath = (e.target as HTMLElement | null)?.dataset?.fsPath === '1';
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
        return;
      }
      if (inPath || !listing) return;
      const names = listing.entries.map((x) => x.name);
      const at = selected ? names.indexOf(selected) : -1;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const next = Math.max(0, Math.min(names.length - 1, at + (e.key === 'ArrowDown' ? 1 : -1)));
        if (names[next]) setSelected(names[next]);
      } else if (e.key === 'Enter' && chosen) {
        e.preventDefault();
        open(chosen.name, chosen.dir);
      } else if (e.key === 'Backspace' && listing.parent) {
        e.preventDefault();
        load(listing.parent);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  useEffect(() => {
    if (selected) listRef.current?.querySelector(`[data-name="${CSS.escape(selected)}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [selected, listing]);

  const pickLabel = chosen && !chosen.dir ? t('fs.pickFile') : allowDir ? t('fs.pickFolder') : t('fs.pickFile');
  const canPick = !!listing && ((!!chosen && !chosen.dir) || allowDir);

  return (
    <div className="fixed inset-0 z-[70] flex items-center justify-center bg-black/60 p-4" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        role="dialog"
        aria-label={title}
        className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-2xl shadow-2xl flex flex-col text-jb-text text-xs max-h-[80vh]"
      >
        <div className="flex items-center justify-between px-4 py-2.5 border-b border-jb-border">
          <div className="min-w-0">
            <h3 className="text-sm font-semibold">{title}</h3>
            <p className="flex items-center space-x-1 text-[10px] text-jb-muted">
              <HardDrive className="w-3 h-3 shrink-0" aria-hidden />
              <span>{t('fs.serverHint')}</span>
            </p>
          </div>
          <button onClick={onClose} aria-label={t('common.cancel')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex items-center space-x-1.5 px-3 py-2 border-b border-jb-border">
          <button
            title={t('fs.up')}
            aria-label={t('fs.up')}
            disabled={!listing?.parent}
            onClick={() => listing?.parent && load(listing.parent)}
            className="p-1 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover disabled:opacity-40"
          >
            <ArrowUp className="w-3.5 h-3.5" />
          </button>
          {(listing?.roots.length ?? 0) > 1 && (
            <select
              value={listing?.roots.find((r) => listing.path.toLowerCase().startsWith(r.toLowerCase())) ?? ''}
              onChange={(e) => load(e.target.value)}
              aria-label={t('fs.drive')}
              className="bg-jb-bg border border-jb-border rounded px-1 py-1 text-xs font-mono"
            >
              {listing!.roots.map((r) => (
                <option key={r} value={r}>
                  {r}
                </option>
              ))}
            </select>
          )}
          <input
            data-fs-path="1"
            value={pathInput}
            onChange={(e) => setPathInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                load(pathInput);
              }
            }}
            spellCheck={false}
            className="flex-1 min-w-0 bg-jb-bg border border-jb-border rounded px-2 py-1 font-mono focus:outline-none focus:border-jb-accent"
          />
        </div>

        <div ref={listRef} className="flex-1 min-h-[240px] overflow-y-auto py-1" aria-busy={loading}>
          {error && <div className="px-3 py-2 text-jb-error break-words">{error}</div>}
          {listing && listing.entries.length === 0 && !error && <div className="px-3 py-2 text-jb-muted">{t('fs.empty')}</div>}
          {listing?.entries.map((e) => (
            <div
              key={`${e.dir ? 'd' : 'f'}:${e.name}`}
              data-name={e.name}
              onClick={() => setSelected(e.name)}
              onDoubleClick={() => open(e.name, e.dir)}
              className={`flex items-center justify-between px-3 py-1 cursor-pointer ${selected === e.name ? 'bg-jb-accent/25' : 'hover:bg-jb-hover'}`}
            >
              <span className="flex items-center space-x-2 min-w-0">
                {e.dir ? <Folder className="w-3.5 h-3.5 shrink-0 text-jb-icon" /> : <File className="w-3.5 h-3.5 shrink-0 text-jb-icon" />}
                <span className="truncate font-mono">{e.name}</span>
              </span>
              <span className="ml-3 shrink-0 text-[10px] text-jb-muted">{formatSize(e.size)}</span>
            </div>
          ))}
          {listing?.truncated && <div className="px-3 py-1 text-[10px] text-jb-muted">{t('fs.truncated')}</div>}
        </div>

        <div className="flex items-center justify-between gap-3 px-3 py-2 border-t border-jb-border">
          <label className="flex items-center space-x-1.5 min-w-0 text-jb-muted cursor-pointer">
            <input type="checkbox" checked={allFiles} onChange={(e) => setAllFiles(e.target.checked)} />
            <span className="shrink-0">{t('fs.allFiles')}</span>
            {exts.length > 0 && !allFiles && <span className="truncate font-mono text-[10px]">*.{exts.join(' *.')}</span>}
          </label>
          <span className="flex items-center space-x-2 shrink-0">
            <button onClick={onClose} className="px-3 py-1.5 whitespace-nowrap bg-jb-hover hover:bg-jb-border rounded">
              {t('common.cancel')}
            </button>
            <button onClick={pick} disabled={!canPick} className="px-3 py-1.5 whitespace-nowrap bg-jb-accent text-white rounded disabled:opacity-40">
              {pickLabel}
            </button>
          </span>
        </div>
      </div>
    </div>
  );
};
