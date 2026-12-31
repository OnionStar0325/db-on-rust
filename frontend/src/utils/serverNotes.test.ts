import { readdirSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import type { TFunction } from '../i18n';
import { en } from '../i18n/locales/en';
import { ko } from '../i18n/locales/ko';
import { localizeCheck, localizeServerNote } from './serverNotes';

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

  it('translates the notice that a session was closed, wherever the server puts it', () => {
    const closed = 'The session connection was closed; all uncommitted changes in this console were rolled back.';
    const ko = '세션 연결을 닫았습니다. 이 콘솔에서 커밋하지 않은 변경은 모두 롤백되었습니다.';
    expect(toKo(closed)).toBe(ko);
    expect(toKo(`Cancelled by user. ${closed}`)).toBe(`사용자가 취소했습니다. ${ko}`);
    expect(toKo(`Query timed out after 5 s and was cancelled. ${closed}`)).toBe(`실행 시간 제한(5초)을 넘겨 취소했습니다. ${ko}`);
    expect(toKo(`${DEADLOCK}. The session was closed.`)).toBe(`${DEADLOCK}. 세션을 닫았습니다.`);
  });

  it('translates sentences of the server and keeps the kind of error and the database text', () => {
    expect(toKo('read-only connection: changes cannot be applied')).toBe('읽기 전용 접속에는 변경을 적용할 수 없습니다');
    expect(toKo('3 row(s) affected (expected 1): the row was changed or deleted by someone else. Rolled back.')).toBe(
      '3개 행이 바뀌었습니다(1개여야 함). 다른 사용자가 행을 바꾸거나 삭제했습니다. 롤백했습니다.',
    );
    expect(toKo('Database connection error: connection pool exhausted: all 5 connections are in use (waited 30s)')).toBe(
      'Database connection error: 연결 5개를 모두 사용 중입니다(30초 기다림)',
    );
    expect(toKo('Cancelled by user. Its changes could not be undone (ORA-01086: savepoint (x) $& {n}): roll back the transaction')).toBe(
      '사용자가 취소했습니다. 문장의 변경을 되돌리지 못했습니다(ORA-01086: savepoint (x) $& {n}). 트랜잭션을 롤백하세요.',
    );
    expect(toKo('Cancelled by user. Could not roll back this apply (Query execution error: gone): commit or roll back the transaction yourself.')).toBe(
      '사용자가 취소했습니다. 이번 적용을 롤백하지 못했습니다(Query execution error: gone). 트랜잭션을 직접 커밋하거나 롤백하세요.',
    );
    // 값으로 시작하는 문장은 DB 의 오류 원문일 수 있다
    expect(toKo('t is not a table')).toBe('t 은(는) 테이블이 아닙니다');
    expect(toKo('Query execution error: "t" is not a table')).toBe('Query execution error: "t" is not a table');
  });

  it('translates the messages of the editor check', () => {
    const check = (s: string) => localizeCheck(s, translate(ko));
    expect(check("Unknown column 'a' in table 't'")).toBe("테이블 't' 에 없는 컬럼: 'a'");
    expect(check("Column alias 'x' cannot be used in a subquery in the WHERE clause")).toBe("WHERE 절의 서브쿼리에서는 컬럼 별칭 'x' 을(를) 쓸 수 없습니다");
    expect(check("Column alias 'x' cannot be used in GROUP BY")).toBe("GROUP BY에서는 컬럼 별칭 'x' 을(를) 쓸 수 없습니다");
    expect(check('Expected: end of statement, found: x')).toBe('Expected: end of statement, found: x');
    for (const s of ["Unknown column 'a' in table 't'", "Column alias 'x' cannot be used in an expression in ORDER BY"]) expect(localizeCheck(s, translate(en))).toBe(s);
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

  it('has only sentences that the server really sends', () => {
    const text = SOURCES.map((s) => s.text).join('\n');
    const keys = (Object.keys(en) as (keyof typeof en)[]).filter((k) => /^(server|check)\./.test(k));
    expect(keys.length).toBeGreaterThan(80);
    for (const k of keys) {
      // 별칭 문장의 "in …" 은 Rust 에서 따로 이어 붙인다
      for (const part of en[k].split(/\{\w+\}|(?<= cannot be used) (?=in\b)/)) expect(text, k).toContain(part.trim());
    }
  });

  it('translates every sentence the server sends', () => {
    const missing: string[] = [];
    let seen = 0;
    for (const { file, text } of SOURCES) {
      for (const [, literal] of text.matchAll(/"((?:[^"\\\n]|\\.)*)"/g)) {
        if (!isSentence(literal) || NOT_TRANSLATED.some((r) => r.test(literal))) continue;
        seen++;
        if (Object.values(en).includes(literal)) continue;
        // {…} 자리에 아무 값이나 넣고 번역한 결과에 영어 문장이 남으면 목록에 없는 문장이다
        const said = literal.replace(/\{[^{}]*\}/g, '7');
        const shown = said.startsWith('Column alias') || file.endsWith('validate.rs') ? localizeCheck(said, translate(ko)) : toKo(said);
        if (!/[가-힣]/.test(shown) || /[a-z]{2,} [a-z]{2,}/.test(shown.replace(/`[^`]*`/g, ''))) missing.push(`${file}: ${literal}`);
      }
    }
    expect(seen).toBeGreaterThan(80);
    expect(missing.join('\n')).toBe('');
  });
});

/** 시험 코드, 주석, 로그를 뺀 서버 소스 */
const SOURCES = ['db-core', 'db-drivers', 'db-server'].flatMap((crate) => {
  const dir = new URL(`../../../crates/${crate}/src/`, import.meta.url);
  return readdirSync(dir)
    .filter((f) => f.endsWith('.rs'))
    .map((f) => {
      const text = readFileSync(new URL(f, dir), 'utf8').replace(/\r/g, '');
      return {
        file: `${crate}/${f}`,
        text: text
          .replace(/^#\[cfg\(test\)\]\nmod [\s\S]*$/m, '')
          .replace(/^\s*\/\/.*$/gm, '')
          .replace(/\\\n\s*/g, '')
          .replace(/(?:tracing::\w+|e?println|assert\w*|panic|unreachable)!\([^;]*;/g, '')
          .replace(/\.expect\("[^"]*"\)/g, ''),
      };
    });
});

/** 영어 문장처럼 보이는 문자열. SQL 은 뺀다 */
const isSentence = (s: string) =>
  /[a-z]{2,} [a-z(']/.test(s) &&
  !/ (?:FROM|WHERE|AND|JOIN|AS|BY) /.test(s) &&
  !/^\s*(?:select|insert|from|where|and|or|order|join|begin|declare|if|update|delete|show|pragma|left|case|union|alter|create|group|start|commit)\b/.test(s);

/** 번역하지 않는 것과 그 이유 */
const NOT_TRANSLATED = [
  // DB 의 오류 원문 앞에 붙는 오류 종류
  /^(?:Database connection|Query execution|Transaction|Parameter binding|Schema metadata retrieval|Serialization|Regular expression|Unknown) error: \{0\}$/,
  /^Driver not supported or not implemented: \{0\}$/,
  /^(?:(?:MySQL|Oracle|PostgreSQL|TCP) connection failed|Invalid ADO connection string|MSSQL (?:query|execute|execute statement|result fetch) error|TDS handshake failed|TLS setup failed): \{/,
  // 화면에 나오지 않는 것: 오류 원문을 찾는 글자, 이름, 응답 본문만 있는 거절, 앱 밖의 안내
  /^(?:login failed|untrusted domain|invalid peer|sql parser error:|compound unit|invalid number)/,
  /\((?:Native TDS|ODPI-C \/ Instant Client|Embedded Native|TDS|Live Native)\)$/,
  /^(?:forbidden host|forbidden origin|invalid token|not found|db-on-rust: open the URL)/,
  // 정의 창의 SQL 주석과 자동 완성 설명
  /-- /,
  /^inline view$/,
  // 서버가 화면 언어로 띄우는 OS 확인 창
  /saved database passwords/,
  // 구문 검사: 구문 분석기(sqlparser)의 메시지와 같은 "Expected: …, found: …" 꼴로 이어 쓴다
  /^Expected: |^(?:an?|the) (?:column property|filegroup name|option|option value|savepoint name|rest of the statement)\b|^(?:end of statement|column name or constraint|constraint details|',' or)/,
  /^Subqueries are not allowed in the OUTPUT clause$/,
  // 이어 붙이는 문장의 일부 (check.aliasIn…, server.connectionsKept). 위 시험이 조각을 확인한다
  /^Column alias '\{\}' cannot be used \{\} \{\}$/,
  /^\{e\} \(kept as \{\}\)$/,
  /^in an? (?:subquery|expression) in$/,
];
