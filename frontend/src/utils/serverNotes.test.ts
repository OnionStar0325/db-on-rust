import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import type { TFunction } from '../i18n';
import { en } from '../i18n/locales/en';
import { ko } from '../i18n/locales/ko';
import { localizeServerNote } from './serverNotes';

const translate = (messages: Record<string, string>): TFunction => (key, params) =>
  messages[key].replace(/\{(\w+)\}/g, (m, name) => (params && name in params ? String(params[name]) : m));
const toKo = (text: string) => localizeServerNote(text, translate(ko));
const toEn = (text: string) => localizeServerNote(text, translate(en));

const DEADLOCK = "Query execution error: Server error: `ERROR 40001 (1213): Deadlock found when trying to get lock'";
const ALL = 'The database rolled back the whole transaction: all uncommitted changes, including earlier ones, were discarded';

describe('localizeServerNote', () => {
  it('translates the commit failure but keeps the database error as it is', () => {
    expect(toKo('Nothing was committed: an earlier statement in this transaction failed. All uncommitted changes were rolled back')).toBe(
      '커밋된 변경이 없습니다: 이 트랜잭션의 앞선 문장이 실패했습니다. 커밋하지 않은 변경은 모두 롤백되었습니다.',
    );
    expect(toKo('Nothing was committed: the database had already rolled back the transaction when an earlier statement failed or was cancelled. All uncommitted changes were rolled back')).toBe(
      '커밋된 변경이 없습니다: 앞선 문장이 실패하거나 취소될 때 데이터베이스가 이미 트랜잭션을 롤백했습니다. 커밋하지 않은 변경은 모두 롤백되었습니다.',
    );
    expect(toKo('Nothing was committed: insert violates "fk". Key (a)=(1) $& {n}. All uncommitted changes were rolled back')).toBe(
      '커밋된 변경이 없습니다: insert violates "fk". Key (a)=(1) $& {n}. 커밋하지 않은 변경은 모두 롤백되었습니다.',
    );
  });

  it('translates the notes after an error, a cancel, a timeout and an apply', () => {
    const all = '데이터베이스가 트랜잭션 전체를 롤백했습니다. 앞서 실행한 변경까지 커밋하지 않은 변경이 모두 사라졌습니다.';
    expect(toKo(`${DEADLOCK}. ${ALL}`)).toBe(`${DEADLOCK}. ${all}`);
    expect(toKo(`${DEADLOCK} ${ALL}`)).toBe(`${DEADLOCK} ${all}`);
    expect(toKo(`Cancelled by user. ${ALL}`)).toBe(`사용자가 취소했습니다. ${all}`);
    expect(toKo(`Query timed out after 5 s and was cancelled. ${ALL}`)).toBe(`실행 시간 제한(5초)을 넘겨 취소했습니다. ${all}`);
    expect(toKo('Query timed out after 5 s and was cancelled')).toBe('실행 시간 제한(5초)을 넘겨 취소했습니다');
    expect(toKo('Cancelled by user. Rolled back.')).toBe('사용자가 취소했습니다. 롤백했습니다.');
  });

  it('leaves everything else alone', () => {
    for (const text of ['', DEADLOCK, "ORA-00942: table or view does not exist", 'HTTP 500', `x: Cancelled by user`, 'Cancelled by users', `${ALL} (server text)`]) {
      expect(toKo(text)).toBe(text);
    }
  });

  it('gives the server text back in English', () => {
    for (const text of [
      `${DEADLOCK}. ${ALL}`,
      `Cancelled by user. ${ALL}`,
      'Cancelled by user. Rolled back.',
      'Query timed out after 5 s and was cancelled',
      'Nothing was committed: an earlier statement in this transaction failed. All uncommitted changes were rolled back',
      'The commit could not be confirmed: the database did not answer. Check the data before running this again',
    ]) {
      expect(toEn(text)).toBe(text);
    }
  });

  it('knows exactly the sentences the server sends', () => {
    const crates = new URL('../../../crates/', import.meta.url);
    const rust = ['db-core/src/error.rs', 'db-drivers/src/tx_session.rs', 'db-drivers/src/postgres.rs', 'db-drivers/src/cancel.rs', 'db-server/src/lib.rs']
      .map((f) => readFileSync(new URL(f, crates), 'utf8').replace(/\\\r?\n\s*/g, ''))
      .join('\n');
    const keys = (Object.keys(en) as (keyof typeof en)[]).filter((k) => k.startsWith('server.'));
    expect(keys.length).toBeGreaterThan(10);
    for (const k of keys) {
      for (const part of en[k].split(/\{\w+\}/)) expect(rust, k).toContain(part);
    }
  });
});
