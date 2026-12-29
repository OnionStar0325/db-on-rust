import { stringifyRequest } from './losslessJson';

/**
 * 요청이 가리키는 접속 ID: 본문의 connection_id, 없으면 대상이 하나인 실행의 대상 ID.
 * 같은 URL 의 접속이 여럿일 때(접속 복제) 서버가 그 접속의 설정(공용 캐시, 캐시 대상 스키마, 읽기 전용 등)을 쓰도록 헤더로 보낸다
 */
const connectionIdOf = (body: unknown): string | null => {
  if (!body || typeof body !== 'object') return null;
  const b = body as { connection_id?: unknown; targets?: { id?: unknown }[] };
  if (typeof b.connection_id === 'string') return b.connection_id;
  if (Array.isArray(b.targets) && b.targets.length === 1 && typeof b.targets[0]?.id === 'string') return b.targets[0].id;
  return null;
};

/** JSON 본문으로 POST 요청을 보낸다. 응답 확인과 해석은 호출하는 쪽에서 한다. */
export const postJson = (path: string, body: unknown, signal?: AbortSignal): Promise<Response> => {
  const id = connectionIdOf(body);
  return fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...(id ? { 'X-Connection-Id': id } : {}) },
    signal,
    body: stringifyRequest(body),
  });
};
