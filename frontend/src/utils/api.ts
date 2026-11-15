/** JSON 본문으로 POST 요청을 보낸다. 응답 확인과 해석은 호출하는 쪽에서 한다. */
export const postJson = (path: string, body: unknown, signal?: AbortSignal): Promise<Response> =>
  fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    signal,
    body: JSON.stringify(body),
  });
