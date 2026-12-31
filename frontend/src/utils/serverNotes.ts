/**
 * 서버(db-server, db-drivers, db-core)가 쓴 안내와 오류 문장을 화면 언어로 바꾼다.
 * 서버는 이 문장들을 늘 영어로 보낸다. 앱이 쓴 고정 문장만 찾아 바꾸고, DB 서버가 보낸 오류 원문은 그대로 둔다.
 * 서버 쪽 문장을 고치거나 더하면 en.ts 의 server.*, check.* 도 함께 고친다 (serverNotes.test.ts 가 Rust 소스와 양쪽으로 맞춰 본다).
 */
import type { MessageKey, TFunction } from '../i18n';
import { en } from '../i18n/locales/en';

/** 커밋이 안 된 이유로 앱이 쓰는 문장. 그 밖의 이유는 DB 의 오류 원문이다 */
const REASONS: MessageKey[] = ['server.lostBefore', 'server.abortedBefore', 'server.noAnswer'];
/** 오류 원문 뒤에 붙는 문장 */
const NOTES: MessageKey[] = ['server.allRolledBack', 'server.transactionEnded', 'server.stillWaiting', 'server.applyUndone', 'server.sessionClosed', 'server.sessionEnded', 'server.rolledBack', 'server.certHint', 'server.ntlmHint'];
/** 오류 원문 뒤에 붙고 그 안에 다른 오류 원문이 들어가는 문장 */
const NOTES_WITH_ERROR: MessageKey[] = ['server.applyNotUndone', 'server.changesNotUndone', 'server.statementNotUndone'];

const TIMED_OUT = /^Query timed out after (\d+) s and was cancelled(?=$|\.(?: |$))/;
const CANCELLED = /^Cancelled by user(?=$|\.(?: |$))/;
const NOT_COMMITTED = /^Nothing was committed: ([\s\S]*)\. All uncommitted changes were rolled back$/;
const COMMIT_UNKNOWN = /^The commit could not be confirmed: ([\s\S]*)\. Check the data before running this again$/;

/** 문장 앞에 붙는 오류 종류와 상태 코드. 그대로 둔다 */
const LABEL =
  /^(?:Error: )?(?:HTTP \d+ )?(?:(?:Database connection|Query execution|Transaction|Parameter binding|Schema metadata retrieval|Unknown) error: |Driver not supported or not implemented: )?/;

/** en.ts 문장의 {이름} 자리를 값으로 읽는 정규식 */
const patternOf = (key: MessageKey, lead = '^') => {
  const names: string[] = [];
  const source = en[key]
    .split(/(\{\w+\})/)
    .map((part) => {
      if (!/^\{\w+\}$/.test(part)) return part.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      names.push(part.slice(1, -1));
      return names[names.length - 1] === 'n' ? '(\\d+)' : '([\\s\\S]+?)';
    })
    .join('');
  return { key, names, regex: new RegExp(`${lead}${source}$`) };
};
type Pattern = ReturnType<typeof patternOf>;

/** 고정된 글자가 많은 문장부터: "Unknown column 'a' in table 't'" 를 "Unknown column '…'" 보다 먼저 본다 */
const patternsOf = (prefix: string, except: MessageKey[]): Pattern[] => {
  const fixed = (k: MessageKey) => en[k].replace(/\{\w+\}/g, '').length;
  return (Object.keys(en) as MessageKey[])
    .filter((k) => k.startsWith(prefix) && !except.includes(k))
    .sort((a, b) => fixed(b) - fixed(a))
    .map((k) => patternOf(k));
};

const TAILS = NOTES_WITH_ERROR.map((k) => patternOf(k, '(?:^| )'));
/** 그 자체로 한 문장인 것 */
const SENTENCES = patternsOf('server.', [
  ...REASONS, ...NOTES, ...NOTES_WITH_ERROR, 'server.notCommitted', 'server.commitUnknown', 'server.cancelled', 'server.timedOut',
]);
const CLAUSES: MessageKey[] = ['check.clauseSelect', 'check.clauseFrom', 'check.clauseWhere'];
const CHECKS = patternsOf('check.', CLAUSES);

const valuesOf = (p: Pattern, m: RegExpExecArray) => Object.fromEntries(p.names.map((name, i) => [name, m[i + 1]]));

const localizeSentence = (text: string, t: TFunction): string => {
  const label = LABEL.exec(text)?.[0] ?? '';
  const body = text.slice(label.length);
  for (const p of SENTENCES) {
    // "{name} is not a table" 처럼 값으로 시작하는 문장은 DB 의 오류 원문과 구별되지 않으므로 오류 종류가 앞에 없을 때만 바꾼다
    if (label && en[p.key].startsWith('{')) continue;
    const m = p.regex.exec(body);
    if (m) return label + t(p.key, valuesOf(p, m));
  }
  return text;
};

/** 편집기 검사 메시지 (validate.rs). 구문 분석기가 쓴 메시지는 그대로 둔다 */
export const localizeCheck = (text: string, t: TFunction): string => {
  for (const p of CHECKS) {
    const m = p.regex.exec(text);
    if (!m) continue;
    const values = valuesOf(p, m);
    const clause = CLAUSES.find((k) => en[k] === values.clause);
    return t(p.key, clause ? { ...values, clause: t(clause) } : values);
  }
  return text;
};

export const localizeServerNote = (text: string, t: TFunction): string => {
  const reason = (r: string) => {
    const key = REASONS.find((k) => en[k] === r);
    return key ? t(key) : r;
  };
  const failed = NOT_COMMITTED.exec(text);
  if (failed) return t('server.notCommitted', { reason: reason(failed[1]) });
  const unknown = COMMIT_UNKNOWN.exec(text);
  if (unknown) return t('server.commitUnknown', { reason: reason(unknown[1]) });

  // 뒤에서부터 앱이 붙인 문장을 떼어 낸다
  let rest = text;
  let notes = '';
  for (;;) {
    const key = NOTES.find((k) => rest === en[k] || rest.endsWith(` ${en[k]}`));
    if (key) {
      rest = rest.slice(0, -en[key].length).replace(/ $/, '');
      notes = ` ${t(key)}${notes}`;
      continue;
    }
    const tail = TAILS.map((p) => ({ p, m: p.regex.exec(rest) })).find((x) => x.m);
    if (!tail?.m) break;
    rest = rest.slice(0, tail.m.index);
    notes = ` ${t(tail.p.key, valuesOf(tail.p, tail.m))}${notes}`;
  }
  rest = rest.replace(CANCELLED, () => t('server.cancelled')).replace(TIMED_OUT, (_, n: string) => t('server.timedOut', { n }));
  // "문장. 안내" 의 마침표는 문장에 없던 것일 수 있다
  let said = localizeSentence(rest, t);
  if (said === rest && notes && rest.endsWith('.')) {
    const bare = rest.slice(0, -1);
    const s = localizeSentence(bare, t);
    if (s !== bare) said = `${s}.`;
  }
  return said ? said + notes : notes.trimStart();
};
