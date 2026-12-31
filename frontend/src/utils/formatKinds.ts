import type { ConnectionProfile, DatabaseKind } from '../types';
import { dbKindFromUrl } from './dbKind';

type Profile = Pick<ConnectionProfile, 'connection_url'>;

/**
 * SQL 포맷팅에 보낼 DB 종류.
 *
 * - `kind`: 문장을 읽는 문법. 멀티 DB 탭은 실행할 문장을 고를 때처럼 첫 대상의 것
 * - `targets`: 문장을 실행할 수 있는 DB 들. 하나라도 MySQL 이나 SQL Server 면 서버가 이름의 대소문자를 그대로 둔다
 *
 * 탭에 접속이나 대상이 없으면 어디서 실행할지 모르므로 등록된 접속 전체를 `targets` 로 본다.
 *
 * @param own 탭의 접속 (멀티 DB 탭은 대상 접속들)
 * @param all 등록된 접속 전체
 */
export const formatKindsOf = (own: readonly Profile[], all: readonly Profile[]): { kind?: DatabaseKind; targets: DatabaseKind[] } => {
  const kindsOf = (list: readonly Profile[]) => [...new Set(list.map((c) => dbKindFromUrl(c.connection_url)))];
  const kinds = kindsOf(own);
  return kinds.length > 0 ? { kind: kinds[0], targets: kinds } : { targets: kindsOf(all) };
};
