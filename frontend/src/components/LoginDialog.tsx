import React, { useEffect, useRef, useState } from 'react';
import { AlertCircle, Eye, EyeOff, KeyRound, Loader2, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { ConnectionProfile } from '../types';
import { postJson } from '../utils/api';
import { localizeServerNote } from '../utils/serverNotes';

interface LoginDialogProps {
  /** 비밀번호를 물을 접속 (null 이면 닫힘) */
  connection: ConnectionProfile | null;
  /** 접속에 성공함: 서버가 돌려준 접속 정보 (사용자 이름이 바뀌었을 수 있다) */
  onConnected: (profile: ConnectionProfile) => void;
  onCancel: () => void;
}

/** URL 의 사용자 이름 (`scheme://user@host…`) */
export const userOfUrl = (url: string): string => {
  const m = url.match(/^[a-z0-9+]+:\/\/([^@/?]*)@/i);
  if (!m) return '';
  try {
    return decodeURIComponent(m[1]);
  } catch {
    return m[1];
  }
};

/**
 * 비밀번호를 저장하지 않는 접속에 접속할 때 사용자 이름·비밀번호(암호화 SQLite 는 키)를 묻는다.
 * 접속 정보의 사용자 이름을 미리 채운다. 접속 버튼을 누르면 서버가 실제로 연결해 보고, 실패하면 그 내용을 창에 보여 준다.
 */
export const LoginDialog: React.FC<LoginDialogProps> = ({ connection, onConnected, onCancel }) => {
  const { t } = useI18n();
  const [user, setUser] = useState('');
  const [password, setPassword] = useState('');
  const [show, setShow] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const userRef = useRef<HTMLInputElement>(null);
  const passwordRef = useRef<HTMLInputElement>(null);
  const isSqlite = !!connection && connection.connection_url.startsWith('sqlite');

  // 열릴 때: 사용자 이름을 채우고, 채워져 있으면 비밀번호 칸에, 아니면 사용자 칸에 포커스
  useEffect(() => {
    if (!connection) return;
    const u = userOfUrl(connection.connection_url);
    setUser(u);
    setPassword('');
    setError(null);
    setBusy(false);
    setShow(false);
    requestAnimationFrame(() => (u || isSqlite ? passwordRef.current : userRef.current)?.focus());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connection?.id]);

  // 실패하면 비밀번호 칸을 다시 고른다 (접속하는 동안 입력란이 꺼져 포커스를 잃는다)
  useEffect(() => {
    if (error && !busy) requestAnimationFrame(() => passwordRef.current?.select());
  }, [error, busy]);

  // Esc 로 닫기: 포커스가 창 밖(본문)에 있어도 동작하도록 창 전체에서 받는다
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const cancelRef = useRef(onCancel);
  cancelRef.current = onCancel;
  useEffect(() => {
    if (!connection) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || busyRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      cancelRef.current();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [connection]);

  if (!connection) return null;

  const connect = async () => {
    if (busy) return;
    if (!isSqlite && !user.trim()) {
      setError(t('ds.errUser'));
      userRef.current?.focus();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const res = await postJson(`/api/connections/${encodeURIComponent(connection.id)}/login`, {
        user: isSqlite ? null : user.trim(),
        password,
      });
      if (!res.ok) {
        setError(localizeServerNote(await res.text(), t) || `HTTP ${res.status}`);
        return;
      }
      onConnected((await res.json()) as ConnectionProfile);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const inputCls = 'w-full px-2.5 py-1.5 text-xs bg-jb-bg border border-jb-border rounded text-jb-text focus:outline-none focus:border-jb-accent';
  const labelCls = 'block mb-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider';

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 p-4">
      <form
        role="dialog"
        aria-modal="true"
        aria-labelledby="login-title"
        data-login-dialog
        onSubmit={(e) => {
          e.preventDefault();
          void connect();
        }}
        className="w-full max-w-sm bg-jb-panel border border-jb-border rounded-lg shadow-2xl overflow-hidden text-xs text-jb-text animate-[msgIn_120ms_ease-out]"
      >
        <div className="flex items-center justify-between px-4 py-3 border-b border-jb-border">
          <div className="flex items-center space-x-2 min-w-0">
            <KeyRound className="w-4 h-4 text-jb-icon shrink-0" />
            <h3 id="login-title" className="text-sm font-semibold truncate">{t('login.title', { name: connection.name })}</h3>
          </div>
          <button type="button" onClick={onCancel} disabled={busy} title={t('common.close')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover disabled:opacity-50">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3">
          <p className="text-[11px] text-jb-muted leading-relaxed">{isSqlite ? t('login.descKey') : t('login.desc')}</p>
          {!isSqlite && (
            <div>
              <label className={labelCls} htmlFor="login-user">{t('login.user')}</label>
              <input id="login-user" ref={userRef} value={user} onChange={(e) => setUser(e.target.value)} className={inputCls} autoComplete="username" spellCheck={false} disabled={busy} />
            </div>
          )}
          <div>
            <label className={labelCls} htmlFor="login-password">{isSqlite ? t('login.key') : t('login.password')}</label>
            <div className="relative">
              <input
                id="login-password"
                ref={passwordRef}
                type={show ? 'text' : 'password'}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className={`${inputCls} pr-7`}
                autoComplete="current-password"
                disabled={busy}
              />
              <button type="button" title={show ? t('ds.hidePassword') : t('ds.showPassword')} onClick={() => setShow(!show)} className="absolute right-1.5 top-1.5 text-jb-muted hover:text-jb-text">
                {show ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
              </button>
            </div>
          </div>
          {error && (
            <div role="alert" className="flex items-start space-x-1.5 text-jb-error">
              <AlertCircle className="w-3.5 h-3.5 shrink-0 mt-px" />
              <div className="min-w-0">
                <div className="font-semibold">{t('login.failed')}</div>
                <div className="break-words select-text text-jb-text">{error}</div>
              </div>
            </div>
          )}
        </div>

        <div className="flex justify-end items-center space-x-2 px-4 py-3 border-t border-jb-border">
          <button type="button" onClick={onCancel} disabled={busy} className="px-3 py-1.5 rounded border border-jb-border hover:bg-jb-hover disabled:opacity-50">
            {t('common.cancel')}
          </button>
          <button type="submit" disabled={busy} className="flex items-center space-x-1 px-4 py-1.5 rounded bg-jb-accent text-white font-semibold hover:brightness-110 disabled:opacity-60" data-testid="login-connect">
            {busy && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
            <span>{busy ? t('login.connecting') : t('login.connect')}</span>
          </button>
        </div>
      </form>
    </div>
  );
};
