import React, { useEffect, useRef, useState } from 'react';
import { useMessage } from './MessageDialog';
import { FileBrowser } from './FileBrowser';
import { X, Plus, Trash2, Copy, Link2, PlugZap, CheckCircle2, AlertCircle, Eye, EyeOff, Database, Folder, FolderPlus, FolderOpen, ChevronDown, ChevronRight, Loader2, Pencil, Search, MoreHorizontal } from 'lucide-react';
import { SchemaPicker } from './SchemaPicker';
import { ConnectionProfile } from '../types';
import {
  Section, addGroup, buildSections, deleteGroup, moveConnection, moveGroup, renameGroup, toLayout, LayoutItem,
} from '../utils/groups';
import { useI18n, MessageKey } from '../i18n';
import { PasswordAccess, deniedText } from '../utils/passwordAccess';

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
  /** 공용 캐시 이름 (빈 문자열이면 로컬 캐시) */
  shared_cache: string;
  /** 커넥션 풀 최대 연결 수 (null = 기본) */
  pool_max: number | null;
  /** 커넥션 풀 유휴 시간(초) (null = 기본) */
  pool_idle_secs: number | null;
  /** 기본 트랜잭션 모드: true 면 수동 커밋 */
  manual_commit: boolean;
  /** SQL Server: SELECT 에 WITH (NOLOCK) 이 없으면 경고 */
  warn_nolock: boolean;
  /** 비밀번호(SQLite 는 암호화 키)를 OS 자격 증명 저장소에 저장할지. 저장하지 않으면 접속할 때 묻는다 */
  save_password: boolean;
  /** 그룹 이름 (빈 문자열이면 미분류) */
  group: string;
}

type DbType = 'postgres' | 'mysql' | 'mssql' | 'sqlite' | 'oracle';

// DB 종류는 이름으로만 구분하고 아이콘은 기본 아이콘 색(jb.icon)을 쓴다.
// 빨강·주황 등 브랜드 색은 환경 색(운영/검증)과 헷갈리므로 쓰지 않는다 (DESIGN.md: 색은 환경과 상태에만)
const DB_TYPES: { kind: DbType; label: string; port: string }[] = [
  { kind: 'postgres', label: 'PostgreSQL', port: '5432' },
  { kind: 'mysql', label: 'MySQL', port: '3306' },
  { kind: 'mssql', label: 'SQL Server', port: '1433' },
  { kind: 'sqlite', label: 'SQLite', port: '' },
  { kind: 'oracle', label: 'Oracle', port: '1521' },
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
  /** MSSQL: 서버 인증서를 검증 없이 신뢰 (자체 서명 인증서) */
  trustCert: boolean;
  /** MSSQL 인증 방식: SQL Server 로그인 또는 Windows 인증(NTLM) */
  mssqlAuth: 'sql' | 'ntlm';
  /** MSSQL NTLM 도메인 */
  domain: string;
  url: string;
  name: string;
  level: string;
  readOnly: boolean;
  /** 캐시 대상 스키마 (쉼표 구분 입력) */
  cacheSchemas: string;
  /** 공용 캐시 이름 (비우면 로컬 캐시) */
  sharedCache: string;
  /** 커넥션 풀 최대 연결 수 (빈 문자열 = 기본) */
  poolMax: string;
  /** 커넥션 풀 유휴 시간(분) (빈 문자열 = 기본) */
  poolIdleMin: string;
  /** 기본 트랜잭션 모드: true 면 수동 커밋 */
  manualCommit: boolean;
  /** SQL Server: SELECT 에 WITH (NOLOCK) 이 없으면 경고 */
  warnNolock: boolean;
  group: string;
  /** Oracle 접속 정보 입력 방법: Connection String(호스트/포트/서비스) 또는 TNS(tnsnames.ora 위치 + 별칭) */
  oracleMethod: 'connstr' | 'tns';
  /** tnsnames.ora 파일 경로 또는 그 파일이 있는 디렉터리 */
  tnsAdmin: string;
  tnsName: string;
  /** SQLite 암호화 방식 (SQLite3 Multiple Ciphers). 빈 문자열 = 암호화하지 않은 DB. 키는 password 칸을 쓴다 */
  sqliteCipher: string;
  /** SQLite 암호화 추가 매개변수 (예: legacy=3 kdf_iter=64000) */
  sqliteParams: string;
  /** 비밀번호(키)를 자격 증명 저장소에 저장. 새 접속은 저장하지 않음이 기본 */
  savePassword: boolean;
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
  // MSSQL 은 기본으로 전체 연결을 암호화한다 (드라이버 기본값과 같게)
  ssl: type === 'mssql',
  trustCert: true,
  mssqlAuth: 'sql',
  domain: '',
  url: '',
  name: '',
  level: 'local',
  readOnly: false,
  cacheSchemas: '',
  sharedCache: '',
  poolMax: '',
  poolIdleMin: '',
  manualCommit: false,
  warnNolock: false,
  group: '',
  oracleMethod: 'connstr',
  tnsAdmin: '',
  tnsName: '',
  sqliteCipher: '',
  sqliteParams: '',
  savePassword: false,
});

/** SQLite3 Multiple Ciphers 암호 방식 (서버 SQLITE_CIPHERS 와 같은 이름) */
export const SQLITE_CIPHERS: { value: string; label: string }[] = [
  { value: 'chacha20', label: 'ChaCha20-Poly1305 (sqleet)' },
  { value: 'sqlcipher', label: 'SQLCipher (AES-256)' },
  { value: 'aes256cbc', label: 'AES-256 CBC (wxSQLite3)' },
  { value: 'aes128cbc', label: 'AES-128 CBC (wxSQLite3)' },
  { value: 'rc4', label: 'RC4 (System.Data.SQLite)' },
  { value: 'ascon128', label: 'Ascon-128' },
  { value: 'aegis', label: 'AEGIS' },
];

/** 추가 매개변수 입력(공백·쉼표·& 구분 "이름=값")을 URL 조각 목록으로. 형식이 틀린 항목이 있으면 null */
export const cipherParamList = (text: string): string[] | null => {
  const items = text.split(/[\s,&]+/).filter(Boolean);
  return items.every((x) => /^[A-Za-z_]\w*=[\w.-]+$/.test(x)) ? items : null;
};

const isTnsAlias = (s: string) => /^[A-Za-z][\w.-]*$/.test(s);

export const detectType = (url: string): DbType =>
  (DB_TYPES.find((t) => url.startsWith(t.kind))?.kind ?? 'mssql') as DbType;

export const buildUrl = (f: FormState): string => {
  if (f.mode === 'url') return f.url.trim();
  if (f.type === 'sqlite') {
    const path = `sqlite://${f.filePath.trim()}`;
    if (!f.sqliteCipher) return path;
    // 암호화 DB: ?cipher=…&매개변수…&key=… (키는 서버가 비밀번호처럼 분리해 자격 증명 저장소에 둔다)
    const parts = [`cipher=${f.sqliteCipher}`, ...(cipherParamList(f.sqliteParams) ?? [])];
    if (f.password) parts.push(`key=${encodeURIComponent(f.password)}`);
    return `${path}?${parts.join('&')}`;
  }
  const auth = f.user ? `${encodeURIComponent(f.user)}${f.password ? ':' + encodeURIComponent(f.password) : ''}@` : '';
  if (f.type === 'oracle' && f.oracleMethod === 'tns') {
    const loc = f.tnsAdmin.trim();
    return `oracle://${auth}${f.tnsName.trim()}${loc ? `?tns_admin=${encodeURIComponent(loc)}` : ''}`;
  }
  const port = f.port ? `:${f.port}` : '';
  const db = f.database ? `/${f.database}` : '';
  if (f.type === 'mssql') {
    // SSL 을 끄면 encrypt=disable: TLS 를 아예 쓰지 않는다 (로그인 포함).
    // trustServerCertificate 는 자체 서명 인증서 허용
    const q = new URLSearchParams();
    q.set('encrypt', f.ssl ? 'true' : 'disable');
    q.set('trustServerCertificate', f.trustCert ? 'true' : 'false');
    if (f.mssqlAuth === 'ntlm') {
      q.set('auth', 'ntlm');
      if (f.domain.trim()) q.set('domain', f.domain.trim());
    }
    return `mssql://${auth}${f.host.trim()}${port}${db}?${q.toString()}`;
  }
  const ssl = f.ssl ? '?sslmode=require' : '';
  return `${f.type}://${auth}${f.host.trim()}${port}${db}${ssl}`;
};

/** 저장된 URL을 필드로 역파싱 (실패 시 URL 모드로 폴백) */
const parseUrl = (url: string): Partial<FormState> => {
  const type = detectType(url);
  if (type === 'sqlite') {
    const full = url.replace(/^sqlite:(\/\/)?/, '');
    const q = full.lastIndexOf('?');
    const pairs = q >= 0 ? full.slice(q + 1).split('&').filter(Boolean).map((x) => [x.split('=')[0], x.slice(x.indexOf('=') + 1)]) : [];
    // 물음표 뒤에 cipher= 가 없으면 경로의 일부 (예전 URL)
    const cipher = pairs.find(([k]) => k.toLowerCase() === 'cipher');
    if (!cipher) return { type, filePath: full };
    const dec = (v: string) => {
      try {
        return decodeURIComponent(v.replace(/\+/g, ' '));
      } catch {
        return v;
      }
    };
    const key = pairs.find(([k]) => k.toLowerCase() === 'key');
    return {
      type,
      filePath: full.slice(0, q),
      sqliteCipher: cipher[1].toLowerCase(),
      sqliteParams: pairs
        .filter(([k]) => !['cipher', 'key'].includes(k.toLowerCase()))
        .map(([k, v]) => `${k}=${dec(v)}`)
        .join(' '),
      password: key ? dec(key[1]) : '',
    };
  }
  const m = url.match(/^[a-z]+:\/\/(?:([^:@/]*)(?::([^@/]*))?@)?([^:/?]+)(?::(\d+))?(?:\/([^?]*))?(\?.*)?$/i);
  if (!m) return { type, mode: 'url', url };
  if (type === 'oracle' && !m[5]) {
    // TNS 별칭(oracle://user@ALIAS?tns_admin=경로) → TNS 입력 방법
    if (!m[4] && isTnsAlias(m[3])) {
      return {
        type,
        oracleMethod: 'tns',
        user: m[1] ? decodeURIComponent(m[1]) : '',
        password: m[2] ? decodeURIComponent(m[2]) : '',
        tnsName: m[3],
        tnsAdmin: new URLSearchParams((m[6] ?? '').slice(1)).get('tns_admin') ?? '',
      };
    }
    // 연결 기술자(oracle://user@(DESCRIPTION=...))는 필드로 나눌 수 없으므로 URL 그대로 편집
    return { type, mode: 'url', url };
  }
  const base = {
    type,
    user: m[1] ? decodeURIComponent(m[1]) : '',
    password: m[2] ? decodeURIComponent(m[2]) : '',
    host: m[3],
    port: m[4] ?? '',
    database: m[5] ?? '',
    ssl: /sslmode=require/.test(m[6] ?? ''),
  };
  if (type === 'mssql') {
    // 파라미터 이름은 대소문자를 가리지 않는다. 없으면 드라이버 기본값(암호화, 인증서 신뢰, SQL Server 인증)
    const q = new Map([...new URLSearchParams((m[6] ?? '').slice(1))].map(([k, v]) => [k.toLowerCase(), v]));
    const off = (v: string | undefined) => !!v && /^(false|no|off|0|disable|disabled|notsupported)$/i.test(v);
    return {
      ...base,
      ssl: !off(q.get('encrypt')),
      trustCert: !off(q.get('trustservercertificate')),
      mssqlAuth: /^(ntlm|windows|sspi)$/i.test(q.get('auth') ?? q.get('authentication') ?? '') ? 'ntlm' : 'sql',
      domain: q.get('domain') ?? '',
    };
  }
  return base;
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
    sharedCache: p.shared_cache ?? '',
    poolMax: p.pool_max ? String(p.pool_max) : '',
    poolIdleMin: p.pool_idle_secs ? String(Math.round(p.pool_idle_secs / 60)) : '',
    manualCommit: !!p.manual_commit,
    warnNolock: !!p.warn_nolock,
    // 예전 접속(값 없음)은 저장하는 접속
    savePassword: p.save_password !== false,
    group: p.group ?? '',
  };
};

interface Props {
  isOpen: boolean;
  connections: ConnectionProfile[];
  /** 그룹 순서 (빈 그룹 포함) */
  groups: string[];
  /** 그룹 순서와 접속의 그룹/순서를 서버에 저장 */
  onLayoutChange: (groups: string[], items: LayoutItem[]) => Promise<void>;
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
const browseBtnCls =
  'shrink-0 flex items-center space-x-1 px-2 py-1.5 text-xs rounded border border-jb-border text-jb-text hover:bg-jb-hover';
/** SQLite DB 파일로 흔히 쓰는 확장자 */
const SQLITE_EXTS = ['db', 'sqlite', 'sqlite3', 'db3', 's3db', 'sl3'];

export const DataSourceModal: React.FC<Props> = ({
  isOpen, connections, groups, onLayoutChange, initial, onClose, onSave, onDelete, onTest, onConnect,
}) => {
  const { t, lang } = useI18n();
  const confirmDialog = useMessage();
  const sections = React.useMemo(() => buildSections(connections, groups), [connections, groups]);
  // 저장된 접속 검색: 이름·DB 종류·접속 URL(비밀번호 제외)·환경·그룹 이름에서 찾는다 (공백으로 나눈 단어가 모두 들어 있어야 일치)
  const [query, setQuery] = useState('');
  const searchWords = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const visibleSections = React.useMemo(() => {
    if (searchWords.length === 0) return sections;
    const levelText = (c: ConnectionProfile) => {
      const lv = c.environment.level;
      return typeof lv === 'string' ? lv : lv.custom;
    };
    return sections
      .map((s) => {
        const groupHit = s.name !== null && searchWords.every((w) => s.name!.toLowerCase().includes(w));
        const items = groupHit
          ? s.items
          : s.items.filter((c) => {
              const dbt = DB_TYPES.find((x) => x.kind === detectType(c.connection_url));
              const hay = [c.name, dbt?.label ?? '', c.connection_url, levelText(c), s.name ?? ''].join(' ').toLowerCase();
              return searchWords.every((w) => hay.includes(w));
            });
        return { ...s, items };
      })
      .filter((s) => s.items.length > 0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sections, query]);
  const searching = searchWords.length > 0;
  const matchCount = visibleSections.reduce((n, s) => n + s.items.length, 0);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [drag, setDrag] = useState<{ type: 'conn'; id: string } | { type: 'group'; name: string } | null>(null);
  const [hover, setHover] = useState<string | null>(null); // 드롭 위치 표시용 키

  const commit = (next: Section[]) => {
    if (next === sections) return;
    const layout = toLayout(next);
    onLayoutChange(layout.groups, layout.items);
  };

  const createGroup = () => {
    const name = window.prompt(t('group.newPrompt'));
    if (name && name.trim()) commit(addGroup(sections, name.trim()));
  };

  const renameSection = (name: string) => {
    const to = window.prompt(t('group.renamePrompt'), name);
    if (to && to.trim() && to.trim() !== name && !sections.some((s) => s.name === to.trim())) {
      commit(renameGroup(sections, name, to.trim()));
    }
  };

  const removeSection = async (name: string) => {
    if (await confirmDialog.confirm({ message: t('group.confirmDelete', { name }), danger: true })) commit(deleteGroup(sections, name));
  };

  const pos = (e: React.DragEvent) => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return e.clientY > r.top + r.height / 2;
  };
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [form, setForm] = useState<FormState>(emptyForm());
  // 파일 브라우저: SQLite DB 파일 / Oracle TNS 파일 위치
  const [browse, setBrowse] = useState<'sqlite' | 'tns' | null>(null);
  const [showPw, setShowPw] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  /** 스키마 고르기 창에서 쓸 접속 URL (null 이면 닫힘) */
  const [pickUrl, setPickUrl] = useState<string | null>(null);

  // 저장된 비밀번호 보기: 데스크톱 앱에서만. 서버가 OS 계정을 확인한 뒤 준다 (창이 열려 있는 동안 한 번만 확인)
  const [access] = useState(() => new PasswordAccess());
  const [canUnlock, setCanUnlock] = useState(false);
  /** 화면에 보이는 저장된 비밀번호. 폼 값과 따로 두어, 보기만 하고 저장하면 접속이 바뀌지 않는다 */
  const [revealed, setRevealed] = useState<string | null>(null);
  const [revealing, setRevealing] = useState(false);
  const selectedRef = useRef<string | null>(null);
  selectedRef.current = selectedId;

  const select = (p: ConnectionProfile | null) => {
    setRevealed(null);
    setSelectedId(p?.id ?? null);
    setForm(p ? formFromProfile(p) : emptyForm());
    setMsg(null);
    setShowPw(false);
  };

  useEffect(() => {
    if (isOpen) select(initial);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen, initial]);

  // 창을 닫으면(어느 경로든) 토큰과 화면에 남은 비밀번호를 모두 지운다. 다시 열면 다시 확인한다
  useEffect(() => {
    if (!isOpen) return;
    let open = true;
    fetch('/api/connections/unlock')
      .then((r) => (r.ok ? r.json() : null))
      .then((d: { available?: boolean } | null) => open && setCanUnlock(!!d?.available))
      .catch(() => undefined);
    return () => {
      open = false;
      access.close();
      setRevealed(null);
      setRevealing(false);
      setForm(emptyForm());
    };
  }, [isOpen, access]);

  if (!isOpen) return null;

  const set = <K extends keyof FormState>(k: K, v: FormState[K]) => setForm((f) => ({ ...f, [k]: v }));

  const changeType = (type: DbType) =>
    setForm((f) => ({ ...f, type, port: DB_TYPES.find((t) => t.kind === type)!.port, ssl: type === 'mssql' ? true : f.ssl }));

  const url = buildUrl(form);
  const typeInfo = DB_TYPES.find((t) => t.kind === form.type)!;
  /** URL 로 입력하면 URL 의 DB 종류 */
  const effectiveType = form.mode === 'url' ? detectType(url) : form.type;

  const saved = connections.find((c) => c.id === selectedId);
  /** 비밀번호를 새로 입력하지 않았고 저장된 비밀번호가 있음 (DB 종류를 바꾸면 다른 접속이 되므로 제외) */
  const usesSaved = !!saved?.has_password && !form.password && detectType(saved.connection_url) === effectiveType;
  const canReveal = usesSaved && canUnlock;
  const shownSaved = canReveal ? revealed : null;

  const reveal = async () => {
    const id = selectedId;
    if (!id || revealing) return;
    setRevealing(true);
    setMsg(null);
    const r = await access.reveal(id, lang);
    if (r.kind === 'closed') return;
    setRevealing(false);
    // 확인하는 동안 다른 접속을 골랐으면 보여주지 않는다 (확인은 유효하므로 다시 누르면 바로 보인다)
    if (selectedRef.current !== id) return;
    if (r.kind === 'password') setRevealed(r.password);
    else setMsg({ ok: false, text: deniedText(t, r.denied) });
  };

  /** 비밀번호(키) 입력란의 값. 보이는 저장된 비밀번호를 고치면 그때부터 새로 입력한 값이 된다 */
  const passwordProps = {
    type: showPw || shownSaved !== null ? 'text' : 'password',
    value: shownSaved ?? form.password,
    onChange: (e: React.ChangeEvent<HTMLInputElement>) => {
      if (shownSaved !== null) setShowPw(true);
      setRevealed(null);
      set('password', e.target.value);
    },
  };
  const eyeCls = 'absolute right-1.5 top-1.5 text-jb-muted hover:text-jb-text disabled:opacity-50';
  /** 저장된 비밀번호는 계정 확인 뒤 보여주고, 새로 입력한 비밀번호는 바로 보이거나 숨긴다. 웹판은 저장된 비밀번호를 볼 수 없어 버튼이 없다 */
  const eyeButton = () => {
    if (usesSaved && !canUnlock) return null;
    if (canReveal) {
      const label = shownSaved !== null ? t('ds.hidePassword') : t('ds.revealPassword');
      return (
        <button type="button" title={label} aria-label={label} disabled={revealing} onClick={() => (shownSaved !== null ? setRevealed(null) : void reveal())} className={eyeCls} data-testid="reveal-password">
          {revealing ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : shownSaved !== null ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
        </button>
      );
    }
    const label = showPw ? t('ds.hidePassword') : t('ds.showPassword');
    return (
      <button type="button" title={label} aria-label={label} onClick={() => setShowPw(!showPw)} className={eyeCls}>
        {showPw ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
      </button>
    );
  };

  const oracleTns = form.mode === 'fields' && form.type === 'oracle' && form.oracleMethod === 'tns';

  const toInput = (): DataSourceInput => ({
    name: form.name.trim() || `${typeInfo.label} @ ${form.type === 'sqlite' ? form.filePath : oracleTns ? form.tnsName.trim() : form.host}`,
    level: form.level,
    connection_url: url,
    read_only: form.readOnly,
    cache_schemas: form.cacheSchemas.split(/[\s,;]+/).map((s) => s.trim()).filter(Boolean),
    shared_cache: form.sharedCache.trim(),
    pool_max: parseInt(form.poolMax, 10) > 0 ? Math.min(parseInt(form.poolMax, 10), 50) : null,
    pool_idle_secs: parseFloat(form.poolIdleMin) > 0 ? Math.round(parseFloat(form.poolIdleMin) * 60) : null,
    manual_commit: form.manualCommit,
    // SQL Server 가 아니면 저장하지 않는다
    warn_nolock: effectiveType === 'mssql' && form.warnNolock,
    save_password: form.savePassword,
    group: form.group.trim(),
  });

  const validate = (): string | null => {
    if (form.mode === 'url') return url ? null : t('ds.errUrl');
    if (form.type === 'sqlite') {
      if (!form.filePath.trim()) return t('ds.errFile');
      if (form.sqliteCipher) {
        if (cipherParamList(form.sqliteParams) === null) return t('ds.errCipherParams');
        // 새 접속은 키가 필요하다 (저장된 접속은 비워 두면 저장된 키를 쓴다)
        if (!form.password && !selectedId && form.savePassword) return t('ds.errCipherKey');
      }
      return null;
    }
    if (oracleTns) {
      if (!isTnsAlias(form.tnsName.trim())) return t('ds.errTnsName');
      return form.user.trim() ? null : t('ds.errUser');
    }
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

  // 캐시 대상 스키마 고르기: 지금 입력한 접속 정보로 접속해 스키마 목록을 읽는다
  const openSchemaPicker = () => {
    const v = validate();
    if (v) return setMsg({ ok: false, text: v });
    setMsg(null);
    setPickUrl(url);
  };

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
      { name: `${p.name} ${t('ds.copySuffix')}`, level: typeof p.environment.level === 'string' ? p.environment.level : p.environment.level.custom, connection_url: p.connection_url, read_only: p.read_only, cache_schemas: p.cache_schemas ?? [], group: p.group ?? '', shared_cache: p.shared_cache ?? '', pool_max: p.pool_max ?? null, pool_idle_secs: p.pool_idle_secs ?? null, manual_commit: !!p.manual_commit, warn_nolock: !!p.warn_nolock, save_password: p.save_password !== false },
      null,
    );
    if (typeof res !== 'string') select(res);
  };

  const handleDelete = async (p: ConnectionProfile) => {
    if (!(await confirmDialog.confirm({ message: t('ds.confirmDelete', { name: p.name }), envs: [{ label: `${p.name}`, color: p.environment.primary_color }], danger: true }))) return;
    await onDelete(p.id);
    if (selectedId === p.id) select(null);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      {browse && (
        <FileBrowser
          title={browse === 'sqlite' ? t('fs.titleSqlite') : t('fs.titleTns')}
          initialPath={browse === 'sqlite' ? form.filePath : form.tnsAdmin}
          exts={browse === 'sqlite' ? SQLITE_EXTS : ['ora']}
          allowDir={browse === 'tns'}
          onPick={(path) => {
            // SQLite URL 은 슬래시 경로로 (sqlite://C:/data/a.db). TNS 위치는 그대로
            if (browse === 'sqlite') set('filePath', path.replace(/\\/g, '/'));
            else set('tnsAdmin', path);
            setBrowse(null);
          }}
          onClose={() => setBrowse(null)}
        />
      )}
      <SchemaPicker
        connectionUrl={pickUrl}
        kind={effectiveType}
        selected={form.cacheSchemas.split(/[\s,;]+/).filter(Boolean)}
        onApply={(list) => {
          set('cacheSchemas', list.join(', '));
          setPickUrl(null);
        }}
        onClose={() => setPickUrl(null)}
      />
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-4xl h-[600px] max-h-full shadow-2xl overflow-hidden text-xs text-jb-text flex flex-col">
        <div className="flex items-center justify-between px-4 py-2.5 border-b border-jb-border bg-jb-header shrink-0">
          <h3 className="text-sm font-semibold">{t('ds.title')}</h3>
          <button onClick={onClose} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex-1 flex min-h-0">
          {/* 좌측: 저장된 접속 목록 */}
          <div data-find-scope className="w-60 shrink-0 border-r border-jb-border flex flex-col bg-jb-bg">
            <div className="p-2 border-b border-jb-border">
              <button
                onClick={() => select(null)}
                className="w-full flex items-center justify-center space-x-1 py-1.5 rounded bg-jb-accent text-white font-semibold hover:opacity-90"
              >
                <Plus className="w-3.5 h-3.5" />
                <span>{t('ds.new')}</span>
              </button>
            </div>
            {/* 저장된 접속 검색 (Saved Connections 라벨 위). Enter: 첫 번째 결과 선택, Esc: 검색어 지우기 */}
            <div className="p-2 border-b border-jb-border">
              <div className="relative flex items-center">
                <Search className="absolute left-1.5 w-3.5 h-3.5 shrink-0 text-jb-muted pointer-events-none" />
                <input
                  data-find-input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Escape' && query) {
                      e.preventDefault();
                      e.stopPropagation();
                      setQuery('');
                    } else if (e.key === 'Enter') {
                      const first = visibleSections[0]?.items[0];
                      if (first) {
                        e.preventDefault();
                        select(first);
                      }
                    }
                  }}
                  placeholder={t('ds.searchPlaceholder')}
                  aria-label={t('ds.searchPlaceholder')}
                  spellCheck={false}
                  className="w-full bg-jb-panel border border-jb-border text-jb-text text-[11px] rounded pl-6 pr-6 py-1 focus:outline-none focus:border-jb-accent"
                />
                {query && (
                  <button title={t('tree.searchClear')} onClick={() => setQuery('')} className="absolute right-1 p-0.5 text-jb-muted hover:text-jb-text rounded">
                    <X className="w-3 h-3 shrink-0" />
                  </button>
                )}
              </div>
              {searching && (
                <div className="mt-1 text-[10px] text-jb-muted" aria-live="polite">
                  {matchCount > 0 ? t('ds.searchMatches', { n: matchCount }) : t('ds.searchNone')}
                </div>
              )}
            </div>
            <div className="flex-1 overflow-y-auto p-1 space-y-0.5" onDragEnd={() => { setDrag(null); setHover(null); }}>
              <div className="flex items-center justify-between px-2 py-1">
                <span className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('ds.saved')}</span>
                <button onClick={createGroup} title={t('group.new')} className="flex items-center space-x-0.5 text-[10px] text-jb-muted hover:text-jb-text">
                  <FolderPlus className="w-3 h-3" />
                  <span>{t('group.new')}</span>
                </button>
              </div>

              {visibleSections.map((section) => {
                const key = section.name ?? '__ungrouped__';
                // 검색 중에는 결과가 있는 그룹을 모두 펼친다
                const isOpen = searching || !collapsed[key];
                const showHeader = section.name !== null || sections.length > 1;
                return (
                  <div key={key}>
                    {showHeader && (
                      <div
                        draggable={section.name !== null && !searching}
                        onDragStart={(e) => {
                          if (section.name === null) return;
                          e.dataTransfer.effectAllowed = 'move';
                          e.dataTransfer.setData('text/plain', section.name);
                          setDrag({ type: 'group', name: section.name });
                        }}
                        onDragOver={(e) => {
                          if (!drag) return;
                          e.preventDefault();
                          setHover(drag.type === 'group' ? `g:${key}:${pos(e) ? 'a' : 'b'}` : `gh:${key}`);
                        }}
                        onDragLeave={() => setHover(null)}
                        onDrop={(e) => {
                          e.preventDefault();
                          if (drag?.type === 'conn') commit(moveConnection(sections, drag.id, { kind: 'group', name: section.name }));
                          else if (drag?.type === 'group' && section.name !== null) commit(moveGroup(sections, drag.name, section.name, pos(e)));
                          setDrag(null);
                          setHover(null);
                        }}
                        className={`group flex items-center justify-between px-1.5 py-1 rounded cursor-pointer text-jb-text ${
                          hover === `gh:${key}` ? 'bg-jb-accent/25' : 'hover:bg-jb-hover/60'
                        } ${hover === `g:${key}:b` ? 'border-t-2 border-jb-accent' : ''} ${hover === `g:${key}:a` ? 'border-b-2 border-jb-accent' : ''}`}
                        onClick={() => setCollapsed((c) => ({ ...c, [key]: isOpen }))}
                      >
                        <span className="flex items-center space-x-1 min-w-0">
                          {isOpen ? <ChevronDown className="w-3 h-3 text-jb-muted shrink-0" /> : <ChevronRight className="w-3 h-3 text-jb-muted shrink-0" />}
                          <Folder className="w-3.5 h-3.5 text-jb-icon shrink-0" />
                          <span className="truncate font-semibold">{section.name ?? t('group.ungrouped')}</span>
                          <span className="text-[10px] text-jb-muted">({section.items.length})</span>
                        </span>
                        {section.name !== null && (
                          <span className="hidden group-hover:flex items-center text-jb-muted">
                            <button title={t('group.rename')} onClick={(e) => { e.stopPropagation(); renameSection(section.name as string); }} className="p-1 hover:text-jb-text">
                              <Pencil className="w-3 h-3" />
                            </button>
                            <button title={t('group.delete')} onClick={(e) => { e.stopPropagation(); removeSection(section.name as string); }} className="p-1 hover:text-jb-error">
                              <Trash2 className="w-3 h-3" />
                            </button>
                          </span>
                        )}
                      </div>
                    )}

                    {isOpen && (
                      <div className={showHeader ? 'ml-3 space-y-0.5' : 'space-y-0.5'}>
                        {section.items.length === 0 && section.name !== null && (
                          <div className="px-2 py-1 text-[10px] text-jb-muted italic">{t('group.empty')}</div>
                        )}
                        {section.items.map((c) => {
                          const dbt = DB_TYPES.find((x) => x.kind === detectType(c.connection_url))!;
                          return (
                            <div
                              key={c.id}
                              draggable={!searching}
                              onDragStart={(e) => {
                                e.dataTransfer.effectAllowed = 'move';
                                e.dataTransfer.setData('text/plain', c.id);
                                setDrag({ type: 'conn', id: c.id });
                              }}
                              onDragOver={(e) => {
                                if (drag?.type !== 'conn' || drag.id === c.id) return;
                                e.preventDefault();
                                setHover(`c:${c.id}:${pos(e) ? 'a' : 'b'}`);
                              }}
                              onDragLeave={() => setHover(null)}
                              onDrop={(e) => {
                                e.preventDefault();
                                if (drag?.type === 'conn' && drag.id !== c.id) {
                                  commit(moveConnection(sections, drag.id, { kind: 'conn', id: c.id, after: pos(e) }));
                                }
                                setDrag(null);
                                setHover(null);
                              }}
                              onClick={() => select(c)}
                              className={`group flex items-center justify-between px-2 py-1.5 rounded cursor-pointer border-l-2 ${
                                selectedId === c.id ? 'bg-jb-hover' : 'hover:bg-jb-hover/60'
                              } ${hover === `c:${c.id}:b` ? 'border-t-2 border-t-jb-accent' : ''} ${hover === `c:${c.id}:a` ? 'border-b-2 border-b-jb-accent' : ''} ${
                                drag?.type === 'conn' && drag.id === c.id ? 'opacity-40' : ''
                              }`}
                              style={{ borderLeftColor: c.environment.primary_color }}
                            >
                              <div className="min-w-0">
                                <div className="truncate font-semibold">
                                  {c.name}
                                  {c.secret_missing && (
                                    <span className="ml-1 text-jb-warn" title={t('ds.secretMissing')}>
                                      ⚠
                                    </span>
                                  )}
                                </div>
                                <div className="truncate text-[10px] text-jb-muted">{dbt.label}</div>
                              </div>
                              <div className="hidden group-hover:flex items-center text-jb-muted">
                                <button title={t('ds.duplicate')} onClick={(e) => { e.stopPropagation(); handleDuplicate(c); }} className="p-1 hover:text-jb-text">
                                  <Copy className="w-3 h-3" />
                                </button>
                                <button title={t('ds.delete')} onClick={(e) => { e.stopPropagation(); handleDelete(c); }} className="p-1 hover:text-jb-error">
                                  <Trash2 className="w-3 h-3" />
                                </button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })}

              {searching && matchCount === 0 && <div className="px-2 py-2 text-[11px] text-jb-muted">{t('ds.searchNone')}</div>}

              {/* 그룹이 있을 때: 여기로 놓으면 그룹에서 빼냄 */}
              {sections.length > 1 && drag?.type === 'conn' && (
                <div
                  onDragOver={(e) => { e.preventDefault(); setHover('ungroup'); }}
                  onDragLeave={() => setHover(null)}
                  onDrop={(e) => {
                    e.preventDefault();
                    commit(moveConnection(sections, drag.id, { kind: 'group', name: null }));
                    setDrag(null);
                    setHover(null);
                  }}
                  className={`mt-1 px-2 py-2 rounded border border-dashed text-[10px] text-center ${
                    hover === 'ungroup' ? 'border-jb-accent text-jb-accent' : 'border-jb-border text-jb-muted'
                  }`}
                >
                  {t('group.dropUngroup')}
                </div>
              )}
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
                        <Database className="w-4 h-4 mb-1 text-jb-icon" />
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
                  {/* URL 로 편집하는 접속에는 비밀번호 칸이 없으므로 저장된 비밀번호만 따로 보여준다 */}
                  {canReveal && (
                    <div className="mt-3">
                      <label className={labelCls}>{t('ds.savedPassword')}</label>
                      <div className="relative">
                        <input readOnly type={shownSaved !== null ? 'text' : 'password'} value={shownSaved ?? ''} aria-label={t('ds.savedPassword')} className={`${inputCls} pr-7`} />
                        {eyeButton()}
                      </div>
                    </div>
                  )}
                </div>
              ) : form.type === 'sqlite' ? (
                <div>
                  <label className={labelCls}>{t('ds.file')}</label>
                  <div className="flex items-center space-x-1.5">
                    <input value={form.filePath} onChange={(e) => set('filePath', e.target.value)} className={inputCls} placeholder="data/my.db" />
                    <button type="button" onClick={() => setBrowse('sqlite')} title={t('fs.browse')} className={browseBtnCls}>
                      <FolderOpen className="w-3.5 h-3.5" />
                      <span>{t('fs.browse')}</span>
                    </button>
                  </div>
                  {/* 암호화 DB (SQLite3 Multiple Ciphers): 암호 방식과 키, 필요하면 추가 매개변수 */}
                  <div className="grid grid-cols-2 gap-3 mt-3">
                    <div>
                      <label className={labelCls}>{t('ds.cipher')}</label>
                      <select value={form.sqliteCipher} onChange={(e) => set('sqliteCipher', e.target.value)} className={inputCls} data-testid="sqlite-cipher">
                        <option value="">{t('ds.cipherNone')}</option>
                        {SQLITE_CIPHERS.map((c) => (
                          <option key={c.value} value={c.value}>
                            {c.label}
                          </option>
                        ))}
                      </select>
                    </div>
                    {form.sqliteCipher && (
                      <div>
                        <label className={labelCls}>{t('ds.cipherKey')}</label>
                        <div className="relative">
                          <input
                            {...passwordProps}
                            // 저장된 키는 화면으로 받지 않는다: 비워 두면 저장된 키를 그대로 쓴다
                            placeholder={form.savePassword ? (selectedId ? t('ds.cipherKeyKeep') : t('ds.cipherKeyHint')) : t('ds.cipherKeyAsk')}
                            className={`${inputCls} pr-7`}
                            autoComplete="new-password"
                          />
                          {eyeButton()}
                        </div>
                        <label className="mt-1.5 flex items-center space-x-1.5 cursor-pointer w-fit" title={t('ds.saveKeyTitle')}>
                          <input type="checkbox" checked={form.savePassword} onChange={(e) => set('savePassword', e.target.checked)} data-testid="save-key" />
                          <span>{t('ds.saveKey')}</span>
                        </label>
                      </div>
                    )}
                  </div>
                  {form.sqliteCipher && (
                    <div className="mt-3">
                      <label className={labelCls}>{t('ds.cipherParams')}</label>
                      <input value={form.sqliteParams} onChange={(e) => set('sqliteParams', e.target.value)} className={inputCls} placeholder="legacy=3 kdf_iter=64000" spellCheck={false} />
                      <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.cipherHelp')}</p>
                    </div>
                  )}
                </div>
              ) : (
                <>
                  {form.type === 'oracle' && (
                    <div>
                      <label className={labelCls}>{t('ds.oracleMethod')}</label>
                      <div className="flex items-center space-x-4" role="radiogroup">
                        {(['connstr', 'tns'] as const).map((m) => (
                          <label key={m} className="flex items-center space-x-1.5 cursor-pointer">
                            <input
                              type="radio"
                              name="oracle-method"
                              value={m}
                              checked={form.oracleMethod === m}
                              onChange={() => set('oracleMethod', m)}
                            />
                            <span>{m === 'connstr' ? t('ds.oracleConnStr') : t('ds.oracleTns')}</span>
                          </label>
                        ))}
                      </div>
                    </div>
                  )}

                  {oracleTns ? (
                    <>
                      <div>
                        <label className={labelCls}>{t('ds.tnsAdmin')}</label>
                        <div className="flex items-center space-x-1.5">
                          <input
                            value={form.tnsAdmin}
                            onChange={(e) => set('tnsAdmin', e.target.value)}
                            className={inputCls}
                            placeholder="C:\oracle\network\admin\tnsnames.ora"
                          />
                          <button type="button" onClick={() => setBrowse('tns')} title={t('fs.browse')} className={browseBtnCls}>
                            <FolderOpen className="w-3.5 h-3.5" />
                            <span>{t('fs.browse')}</span>
                          </button>
                        </div>
                        <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.tnsAdminHint')}</p>
                      </div>
                      <div>
                        <label className={labelCls}>{t('ds.tnsName')}</label>
                        <input value={form.tnsName} onChange={(e) => set('tnsName', e.target.value)} className={inputCls} placeholder="ORCL" />
                      </div>
                    </>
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

                      <div className="flex items-center space-x-4">
                        <label className="flex items-center space-x-1.5 cursor-pointer w-fit">
                          <input type="checkbox" checked={form.ssl} onChange={(e) => set('ssl', e.target.checked)} />
                          <span>{t('ds.ssl')}</span>
                        </label>
                        {form.type === 'mssql' && (
                          <label className="flex items-center space-x-1.5 cursor-pointer w-fit">
                            <input type="checkbox" checked={form.trustCert} onChange={(e) => set('trustCert', e.target.checked)} />
                            <span>{t('ds.trustCert')}</span>
                          </label>
                        )}
                      </div>
                      {form.type === 'mssql' && (
                        <p className="-mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.mssqlSslHint')}</p>
                      )}
                    </>
                  )}

                  {form.type === 'mssql' && (
                    <div>
                      <label className={labelCls}>{t('ds.mssqlAuth')}</label>
                      <div className="flex items-center space-x-4" role="radiogroup">
                        {(['sql', 'ntlm'] as const).map((a) => (
                          <label key={a} className="flex items-center space-x-1.5 cursor-pointer">
                            <input type="radio" name="mssql-auth" value={a} checked={form.mssqlAuth === a} onChange={() => set('mssqlAuth', a)} />
                            <span>{a === 'sql' ? t('ds.authSql') : t('ds.authNtlm')}</span>
                          </label>
                        ))}
                      </div>
                      {form.mssqlAuth === 'ntlm' && (
                        <div className="mt-2">
                          <label className={labelCls}>{t('ds.domain')}</label>
                          <input value={form.domain} onChange={(e) => set('domain', e.target.value)} className={inputCls} placeholder="CORP" />
                          <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.ntlmHint')}</p>
                        </div>
                      )}
                    </div>
                  )}

                  <div className="grid grid-cols-2 gap-3">
                    <div>
                      <label className={labelCls}>{t('ds.user')}</label>
                      <input value={form.user} onChange={(e) => set('user', e.target.value)} className={inputCls} autoComplete="off" />
                    </div>
                    <div>
                      <label className={labelCls}>{t('ds.password')}</label>
                      <div className="relative">
                        <input
                          {...passwordProps}
                          // 저장된 접속의 비밀번호는 화면으로 받지 않는다: 비워 두면 저장된 비밀번호를 그대로 쓴다
                          placeholder={form.savePassword ? (selectedId ? t('ds.passwordKeep') : undefined) : t('ds.passwordAsk')}
                          className={`${inputCls} pr-7`}
                          autoComplete="new-password"
                        />
                        {eyeButton()}
                      </div>
                      <label className="mt-1.5 flex items-center space-x-1.5 cursor-pointer w-fit" title={t('ds.savePasswordTitle')}>
                        <input type="checkbox" checked={form.savePassword} onChange={(e) => set('savePassword', e.target.checked)} data-testid="save-password" />
                        <span>{t('ds.savePassword')}</span>
                      </label>
                    </div>
                  </div>

                  {!oracleTns && (
                    <div>
                      <label className={labelCls}>{form.type === 'oracle' ? t('ds.serviceName') : t('ds.database')}</label>
                      <input value={form.database} onChange={(e) => set('database', e.target.value)} className={inputCls} />
                    </div>
                  )}
                </>
              )}

              {/* Save Connection 영역 */}
              <div className="pt-3 border-t border-jb-border space-y-3">
                <div className="text-[11px] font-semibold">{t('ds.saveSection')}</div>
                <input value={form.name} onChange={(e) => set('name', e.target.value)} className={inputCls} placeholder={t('ds.name')} />
                <div>
                  <label className={labelCls}>{t('group.field')}</label>
                  <input
                    value={form.group}
                    onChange={(e) => set('group', e.target.value)}
                    list="ds-groups"
                    className={inputCls}
                    placeholder={t('group.ungrouped')}
                  />
                  <datalist id="ds-groups">
                    {groups.map((g) => (
                      <option key={g} value={g} />
                    ))}
                  </datalist>
                  <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('group.fieldHint')}</p>
                </div>
                <div>
                  <label className={labelCls} htmlFor="ds-cache-schemas">{t('ds.cacheSchemas')}</label>
                  <div className="flex space-x-1.5">
                    <input
                      id="ds-cache-schemas"
                      value={form.cacheSchemas}
                      onChange={(e) => set('cacheSchemas', e.target.value)}
                      className={inputCls}
                      placeholder="HR, SCOTT"
                    />
                    {/* 접속해서 볼 수 있는 스키마(계정) 목록에서 고르기. SQLite 는 스키마가 하나뿐이라 없다 */}
                    {effectiveType !== 'sqlite' && (
                      <button
                        type="button"
                        onClick={openSchemaPicker}
                        title={t('ds.pickSchemas')}
                        aria-label={t('ds.pickSchemas')}
                        className={browseBtnCls}
                        data-testid="pick-schemas"
                      >
                        <MoreHorizontal className="w-3.5 h-3.5" />
                      </button>
                    )}
                  </div>
                  <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.cacheSchemasHint')}</p>
                </div>
                <div>
                  <label className={labelCls}>{t('ds.sharedCache')}</label>
                  <input
                    value={form.sharedCache}
                    onChange={(e) => set('sharedCache', e.target.value)}
                    list="ds-shared-caches"
                    className={inputCls}
                    placeholder={t('ds.sharedCacheLocal')}
                  />
                  <datalist id="ds-shared-caches">
                    {Array.from(new Set(connections.map((c) => c.shared_cache?.trim()).filter((n): n is string => !!n))).map((n) => (
                      <option key={n} value={n}>
                        {connections.filter((c) => c.shared_cache?.trim() === n).map((c) => c.name).join(', ')}
                      </option>
                    ))}
                  </datalist>
                  <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.sharedCacheHint')}</p>
                </div>
                <div>
                  <label className={labelCls}>{t('ds.pool')}</label>
                  <div className="grid grid-cols-2 gap-3">
                    <div className="flex items-center space-x-1.5">
                      <input
                        type="number"
                        min={1}
                        max={50}
                        value={form.poolMax}
                        onChange={(e) => set('poolMax', e.target.value)}
                        className={inputCls}
                        placeholder="5"
                      />
                      <span className="shrink-0 text-[10px] text-jb-muted">{t('ds.poolMax')}</span>
                    </div>
                    <div className="flex items-center space-x-1.5">
                      <input
                        type="number"
                        min={1}
                        max={1440}
                        value={form.poolIdleMin}
                        onChange={(e) => set('poolIdleMin', e.target.value)}
                        className={inputCls}
                        placeholder="10"
                      />
                      <span className="shrink-0 text-[10px] text-jb-muted">{t('ds.poolIdle')}</span>
                    </div>
                  </div>
                  <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.poolHint')}</p>
                </div>
                <div>
                  <label className={labelCls}>{t('ds.txMode')}</label>
                  <div className="flex items-center space-x-4">
                    {([false, true] as const).map((manual) => (
                      <label key={String(manual)} className="flex items-center space-x-1.5 cursor-pointer">
                        <input
                          type="radio"
                          name="ds-tx-mode"
                          checked={form.manualCommit === manual}
                          onChange={() => set('manualCommit', manual)}
                        />
                        <span>{manual ? t('tx.manual') : t('tx.auto')}</span>
                      </label>
                    ))}
                  </div>
                  <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.txModeHint')}</p>
                </div>
                {effectiveType === 'mssql' && (
                  <div>
                    <label className="flex items-center space-x-1.5 cursor-pointer">
                      <input type="checkbox" checked={form.warnNolock} onChange={(e) => set('warnNolock', e.target.checked)} />
                      <span>{t('ds.warnNolock')}</span>
                    </label>
                    <p className="mt-1 text-[10px] text-jb-muted leading-relaxed">{t('ds.warnNolockHint')}</p>
                  </div>
                )}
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
                  <span className={`flex items-center space-x-1 ${msg.ok ? 'text-jb-success' : 'text-jb-error'}`} title={msg.text}>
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
