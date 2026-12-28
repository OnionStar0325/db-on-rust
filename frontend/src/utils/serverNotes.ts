/**
 * 서버(db-server, db-drivers)가 DB 오류에 덧붙이는 안내 문장을 화면 언어로 바꾼다.
 * 서버는 이 문장들을 늘 영어로 보낸다. 앱이 쓴 고정 문장만 찾아 바꾸고, DB 서버가 보낸 오류 원문은 그대로 둔다.
 * 서버 쪽 문장을 고치면 en.ts 의 server.* 도 함께 고친다 (serverNotes.test.ts 가 Rust 소스와 맞는지 확인한다).
 */
import type { MessageKey, TFunction } from '../i18n';
import { en } from '../i18n/locales/en';

/** 커밋이 안 된 이유로 앱이 쓰는 문장. 그 밖의 이유는 DB 의 오류 원문이다 */
const REASONS: MessageKey[] = ['server.lostBefore', 'server.abortedBefore', 'server.noAnswer'];
/** 오류 원문 뒤에 붙는 문장 */
const NOTES: MessageKey[] = ['server.allRolledBack', 'server.transactionEnded', 'server.stillWaiting', 'server.applyUndone', 'server.sessionClosed', 'server.rolledBack'];

const TIMED_OUT = /^Query timed out after (\d+) s and was cancelled(?=$|\.(?: |$))/;
const CANCELLED = /^Cancelled by user(?=$|\.(?: |$))/;
const NOT_COMMITTED = /^Nothing was committed: ([\s\S]*)\. All uncommitted changes were rolled back$/;
const COMMIT_UNKNOWN = /^The commit could not be confirmed: ([\s\S]*)\. Check the data before running this again$/;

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
    const key = NOTES.find((k) => rest.endsWith(` ${en[k]}`));
    if (!key) break;
    rest = rest.slice(0, -en[key].length - 1);
    notes = ` ${t(key)}${notes}`;
  }
  rest = rest.replace(CANCELLED, () => t('server.cancelled')).replace(TIMED_OUT, (_, n: string) => t('server.timedOut', { n }));
  return rest + notes;
};
