/**
 * DBMS 별 내장 함수 자료 (이름, 인자 모양, 설명, 필요한 버전, 공식 문서 주소).
 *
 * 원본은 `crates/db-core/builtins/*.json` 하나이고 서버가 `/api/builtins/{kind}` 로 그대로 준다.
 * 자동 완성의 설명, 인자 도움말, 마우스 설명, 글자 색, 사용자 함수 구별(Ctrl+클릭, 트리 동기화)이 모두 이것을 쓴다.
 * 접속한 DBMS 의 것만 처음 쓸 때 받는다.
 */
import type { DatabaseKind } from '../types';

export interface Builtin {
  /** 대문자 이름 */
  name: string;
  kind: string;
  /** 인자 모양. `[]` 선택, `...` 되풀이, `{a | b}` 하나 고르기 */
  forms?: string[];
  returns?: string;
  en?: string;
  ko?: string;
  /** 필요한 버전 */
  since?: string;
  /** 이 버전 문서까지만 있다 */
  until?: string;
  deprecated?: boolean;
  /** 괄호 없이 쓴다 (SYSDATE) */
  bare?: boolean;
  /** FROM 에 쓰는 테이블 함수 */
  table?: boolean;
  /** `이름(` 꼴로 부르지 않는다 */
  nocall?: boolean;
  /** 관리용·내부용 (설명이 없다) */
  minor?: boolean;
  url: string;
}

export interface BuiltinData {
  db: string;
  version: string;
  base: string;
  functions: Builtin[];
}

export interface BuiltinSet {
  kind: DatabaseKind;
  version: string;
  base: string;
  byName: ReadonlyMap<string, Builtin>;
  /** 대문자 이름 전체 */
  names: ReadonlySet<string>;
}

const toSet = (kind: DatabaseKind, data: BuiltinData): BuiltinSet => {
  const byName = new Map(data.functions.map((f) => [f.name, f]));
  return { kind, version: data.version, base: data.base, byName, names: new Set(byName.keys()) };
};

const loaded = new Map<DatabaseKind, BuiltinSet>();
const loading = new Map<DatabaseKind, Promise<BuiltinSet | null>>();

/** 받은 자료를 넣는다 (시험에서도 쓴다) */
export const setBuiltins = (kind: DatabaseKind, data: BuiltinData): BuiltinSet => {
  const s = toSet(kind, data);
  loaded.set(kind, s);
  return s;
};

/** 이미 받은 자료. 아직이면 null */
export const builtinsNow = (kind: DatabaseKind): BuiltinSet | null => loaded.get(kind) ?? null;

/** 자료를 받는다. 실패하면 null 을 돌려주고 다음에 다시 받는다 */
export const loadBuiltins = (kind: DatabaseKind): Promise<BuiltinSet | null> => {
  const have = loaded.get(kind);
  if (have) return Promise.resolve(have);
  let p = loading.get(kind);
  if (!p) {
    p = fetch(`/api/builtins/${kind}`)
      .then((r) => (r.ok ? (r.json() as Promise<BuiltinData>) : Promise.reject(new Error(String(r.status)))))
      .then((data) => setBuiltins(kind, data))
      .catch(() => null)
      .finally(() => loading.delete(kind));
    loading.set(kind, p);
  }
  return p;
};

/** 그 DBMS 의 내장 함수 이름 (대문자). 아직 받지 못했으면 빈 목록 */
export const builtinFunctionsFor = (kind: DatabaseKind): ReadonlySet<string> => builtinsNow(kind)?.names ?? new Set();

/** 공식 문서 주소 */
export const builtinUrl = (set: BuiltinSet, f: Builtin): string => (f.url.startsWith('https://') ? f.url : set.base + f.url);

const PRODUCT: Record<DatabaseKind, string> = {
  oracle: 'Oracle',
  mssql: 'SQL Server',
  mysql: 'MySQL',
  postgres: 'PostgreSQL',
  sqlite: 'SQLite',
  custom: '',
};

export interface BuiltinText {
  /** 화면 언어의 설명 (없으면 빈 문자열) */
  description: string;
  /** 반환, 필요한 버전, 폐기 표시 줄들 */
  notes: string[];
  url: string;
}

type T = (key: 'fn.returns' | 'fn.since' | 'fn.only' | 'fn.until' | 'fn.deprecated' | 'fn.docs', params?: Record<string, string | number>) => string;

export const builtinText = (set: BuiltinSet, f: Builtin, lang: string, t: T): BuiltinText => {
  const product = PRODUCT[set.kind];
  const notes: string[] = [];
  if (f.returns) notes.push(t('fn.returns', { type: f.returns }));
  // `Azure` 처럼 버전이 아니라 제품 이름이면 그 제품에만 있는 것
  if (f.since) notes.push(/^\d/.test(f.since) ? t('fn.since', { version: `${product} ${f.since}` }) : t('fn.only', { product: f.since }));
  if (f.until) notes.push(t('fn.until', { version: `${product} ${f.until}` }));
  else if (f.deprecated) notes.push(t('fn.deprecated'));
  return { description: (lang === 'ko' ? f.ko : f.en) ?? f.en ?? '', notes, url: builtinUrl(set, f) };
};

/** 마크다운에서 특별한 글자를 막는다 (설명에 든 `*`, `<`, `_` 가 그대로 보이게) */
const escapeMd = (s: string) => s.replace(/[\\`*_{}[\]()#+\-!<>|~]/g, '\\$&');

/** 자동 완성 옆 설명과 마우스 설명의 마크다운. 인자 모양은 마우스 설명에만 넣는다 */
export const builtinMarkdown = (set: BuiltinSet, f: Builtin, lang: string, t: T, show: 'all' | 'rest' | 'none'): string => {
  const { description, notes, url } = builtinText(set, f, lang, t);
  const forms = f.forms ?? [];
  const parts: string[] = [];
  const shown = show === 'none' ? [] : show === 'rest' ? forms.slice(1, MAX_FORMS) : forms.length ? forms.slice(0, MAX_FORMS) : [f.name];
  if (shown.length) parts.push('```text\n' + shown.join('\n') + (forms.length > MAX_FORMS ? '\n…' : '') + '\n```');
  if (description) parts.push(escapeMd(description));
  if (notes.length) parts.push(notes.map(escapeMd).join('  \n'));
  if (url.startsWith('https://')) parts.push(`[${escapeMd(t('fn.docs', { version: set.version }))}](${url})`);
  return parts.join('\n\n');
};

/** 설명에 한 번에 보여 주는 인자 모양 수 */
const MAX_FORMS = 8;
