/**
 * 에디터의 내장 함수 도움말: 자동 완성 항목의 인자 모양과 설명, 인자 도움말(`(`, `,`), 마우스 설명.
 * 자료는 utils/sqlBuiltins.ts, 호출을 찾는 규칙은 utils/signatureHelp.ts 에 있다.
 */
import type { TFunction } from '../i18n';
import type { DatabaseKind } from '../types';
import { type Builtin, type BuiltinSet, builtinMarkdown, builtinsNow, loadBuiltins } from '../utils/sqlBuiltins';
import { builtinAt, callAt, chooseForm, maskSql } from '../utils/signatureHelp';
import { tokenize } from '../utils/sqlAliases';
import { isDatepart } from '../utils/sqlDateparts';
import { splitOptionsFor, statementAtOffset } from '../utils/sqlStatements';
import { plainQQuotes } from '../utils/qQuote';
import { SQL_LANGUAGE_IDS } from './sqlLanguage';

/** 자동 완성 목록에서 이름 옆에 보여 주는 인자 모양의 길이 상한 (전체는 옆 설명에) */
const LIST_FORM_MAX = 48;

/** 목록의 이름 옆에 붙일 인자 모양 (`NVL(expr1, expr2)` → `(expr1, expr2)`) */
export const formBeside = (name: string, form: string | undefined): string | undefined => {
  if (!form || !form.toUpperCase().startsWith(name)) return undefined;
  const rest = form.slice(name.length);
  if (!rest) return undefined;
  return rest.length > LIST_FORM_MAX ? `${rest.slice(0, LIST_FORM_MAX - 1)}…` : rest;
};

export interface HelpContext {
  kind: () => DatabaseKind;
  lang: () => string;
  t: () => TFunction;
}

const markdown = (ctx: HelpContext, set: BuiltinSet, f: Builtin, show: 'all' | 'rest' | 'none') => ({ value: builtinMarkdown(set, f, ctx.lang(), ctx.t(), show) });

/** 자동 완성에서 가리킨 내장 함수의 설명 (목록을 만들 때가 아니라 그 항목을 가리켰을 때 만든다) */
export const resolveBuiltin = async (ctx: HelpContext, item: any) => {
  if (!item.builtinName || item.documentation) return item;
  const set = await loadBuiltins(item.builtinKind as DatabaseKind);
  const f = set?.byName.get(item.builtinName);
  if (set && f && set.kind !== 'custom') item.documentation = markdown(ctx, set, f, 'rest');
  return item;
};

/** 마우스나 커서 위치의 내장 함수 (문장 안의 위치). 별칭·컬럼·날짜 부분이면 null */
export const builtinNameAt = (sql: string, offset: number, set: BuiltinSet): { fn: Builtin; start: number; end: number } | null => {
  const tokens = tokenize(maskSql(sql, set.kind));
  const i = tokens.findIndex((t) => t.type === 'word' && offset >= t.start && offset <= t.end);
  if (i < 0) return null;
  const fn = builtinAt(tokens, i, set);
  if (!fn || (tokens[i + 1]?.text !== '(' && isDatepart(tokens, i, splitOptionsFor(set.kind)))) return null;
  return { fn, start: tokens[i].start - (fn.name.startsWith('@@') ? 2 : 0), end: tokens[i].end };
};

/** 마우스 설명 */
export const builtinHover = async (ctx: HelpContext, sql: string, offset: number) => {
  const kind = ctx.kind();
  if (kind === 'custom') return null;
  const set = await loadBuiltins(kind);
  const hit = set && builtinNameAt(sql, offset, set);
  return hit ? { start: hit.start, end: hit.end, contents: [markdown(ctx, set, hit.fn, 'all')] } : null;
};

/** 인자 도움말. 같은 함수 안에서 사용자가 고른 모양은 맞는 동안 그대로 둔다 */
export const builtinSignature = async (ctx: HelpContext, full: string, cursor: number, previous?: { activeSignature: number; signatures: { label: string }[] }) => {
  const kind = ctx.kind();
  if (kind === 'custom') return null;
  const stmt = statementAtOffset(full, cursor, splitOptionsFor(kind));
  if (!stmt || cursor < stmt.start || (cursor > stmt.end && full.slice(stmt.end, cursor).trim())) return null;
  const raw = full.slice(stmt.start, Math.max(stmt.end, cursor));
  const set = builtinsNow(kind) ?? (await loadBuiltins(kind));
  const hit = set && callAt(kind === 'oracle' ? plainQQuotes(raw) : raw, cursor - stmt.start, set);
  if (!hit) return null;
  const kept = previous && previous.signatures[0]?.label === hit.fn.forms?.[0] ? previous.activeSignature : undefined;
  const choice = chooseForm(hit.fn, hit.call, kept);
  if (!choice) return null;
  const documentation = markdown(ctx, set, hit.fn, 'none');
  return {
    signatures: choice.forms.map((f) => ({ label: f.label, documentation, parameters: f.params.map((p) => ({ label: [p.start, p.end] as [number, number] })) })),
    activeSignature: choice.active,
    // 인자를 알 수 없으면 아무 인자도 강조하지 않는다
    activeParameter: choice.param < 0 ? 10_000 : choice.param,
  };
};

/** 인자 도움말 제공자를 등록한다. textOf: 이 에디터의 모델이면 글, 아니면 null */
export const registerSignatureHelp = (monaco: any, ctx: HelpContext, textOf: (model: any) => string | null): { dispose: () => void } =>
  monaco.languages.registerSignatureHelpProvider(SQL_LANGUAGE_IDS, {
    signatureHelpTriggerCharacters: ['(', ','],
    signatureHelpRetriggerCharacters: [')', ' '],
    provideSignatureHelp: async (model: any, position: any, _token: unknown, context: any) => {
      const text = textOf(model);
      if (text === null) return null;
      const value = await builtinSignature(ctx, text, model.getOffsetAt(position), context?.activeSignatureHelp);
      return value ? { value, dispose: () => undefined } : null;
    },
  });

/**
 * 내장 함수를 가리키면 자동 완성 목록 옆에 설명을 바로 펼친다. Monaco 는 처음에 접혀 있고 Ctrl+Space 로 펼친다.
 * 사용자가 접으면 다시 펼칠 때까지 접어 두고, 테이블·컬럼은 Monaco 기본 동작 그대로 둔다.
 * 내부 API 라 구조가 바뀌면 아무것도 하지 않는다
 */
export const openDetailsForBuiltins = (editor: any): boolean => {
  try {
    const widget = editor.getContribution?.('editor.contrib.suggestController')?.widget?.value;
    const visible = widget?._isDetailsVisible;
    const setVisible = widget?._setDetailsVisible;
    if (typeof visible !== 'function' || typeof setVisible !== 'function') return false;
    let closed = false;
    widget._isDetailsVisible = function (this: any) {
      return visible.call(this) || (!closed && !!this._focusedItem?.completion?.builtinName);
    };
    widget._setDetailsVisible = function (this: unknown, value: boolean) {
      closed = !value;
      return setVisible.call(this, value);
    };
    return true;
  } catch {
    return false;
  }
};
