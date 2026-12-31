import { postJson } from '../utils/api';
import { restoreTextCells, parseResultResponse } from '../utils/losslessJson';
import type { AppState, FetchChunk } from './state';
import { localizeServerNote } from '../utils/serverNotes';

// ---- 결과 커서 읽기와 미리 읽기 버퍼
// 화면에 다음 청크가 필요해지기 전에 한 청크를 미리 읽어 둔다(prefetch). 스크롤/키로 끝에 닿으면
// 버퍼의 행을 바로 붙이고 그다음 청크를 다시 미리 읽는다.
// 서버 커서는 순서대로 읽어야 하므로 같은 커서의 요청은 앞 요청이 끝난 뒤에 보낸다(chain).
export function createCursorActions(s: AppState) {
  const { t, message, settings, activeTabId, activeTabIdRef, fetchInfo, setFetchInfo, queryResult, setQueryResult, setTabs, log, cursorChain, prefetched } = s;

  const requestChunk = (cursorId: string, count: number | null): Promise<FetchChunk> => {
    const prev = cursorChain.current.get(cursorId) ?? Promise.resolve();
    const next = prev
      .catch(() => undefined)
      .then(async () => {
        const res = await postJson('/api/query/fetch', { cursor_id: cursorId, count });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return parseResultResponse<FetchChunk>(await res.text());
      });
    cursorChain.current.set(cursorId, next);
    return next;
  };
  const dropBuffer = (cursorId: string | null) => {
    if (!cursorId) return;
    prefetched.current.delete(cursorId);
    cursorChain.current.delete(cursorId);
  };

  // 서버 커서 정리 (실패해도 무시: 서버가 유휴 시간 후 자동 정리)
  const closeCursor = (id: string | null) => {
    if (!id) return;
    dropBuffer(id);
    postJson('/api/query/close-cursor', { cursor_id: id }).catch(() => undefined);
  };

  // 다음 청크 가져오기. all=true 이면 남은 행 전부.
  const fetchMore = async (all = false) => {
    const info = fetchInfo;
    if (!info.cursorId || info.loading || !queryResult) return;
    const tabId = activeTabId;
    const size = settings.exec.fetchSize;
    const cursor = info.cursorId;
    setFetchInfo({ ...info, loading: true });

    try {
      // 미리 읽어 둔 청크가 있으면 그것부터 쓴다 (이미 도착했으면 기다리지 않음)
      const buffered = prefetched.current.get(cursor);
      prefetched.current.delete(cursor);
      let data: FetchChunk | null = buffered ? await buffered.catch(() => null) : null;
      if (!data) {
        data = await requestChunk(cursor, all || size <= 0 ? null : size);
      } else if (all && !data.done && !data.error) {
        // 전부 가져오기: 버퍼 + 남은 행 전부
        const rest = await requestChunk(cursor, null);
        data = { rows: [...data.rows, ...rest.rows], done: rest.done, error: rest.error };
      }
      const newRows = data.rows;
      restoreTextCells(queryResult.columns, newRows);

      if (data.error) {
        const error = localizeServerNote(data.error, t);
        log({ kind: 'error', sql: '', error });
        message.error(t('app.fetchFailedTitle'), error);
      }
      const hasMore = !data.done;
      const cursorId = hasMore ? info.cursorId : null;

      if (activeTabIdRef.current === tabId) {
        setQueryResult((prev) =>
          prev ? { ...prev, rows: [...prev.rows, ...newRows], total_rows: prev.rows.length + newRows.length } : prev,
        );
        setFetchInfo({ cursorId, hasMore, loading: false });
        if (newRows.length > 0) {
          log({ kind: 'fetch', sql: '', rows: newRows.length, total: queryResult.rows.length + newRows.length });
        }
      } else {
        // 가져오는 동안 다른 탭으로 전환했다면 원래 탭의 보관 상태에 반영
        setTabs((prev) =>
          prev.map((x) =>
            x.id === tabId && x.result
              ? {
                  ...x,
                  result: { ...x.result, rows: [...x.result.rows, ...newRows], total_rows: x.result.rows.length + newRows.length },
                  cursorId,
                  hasMore,
                }
              : x,
          ),
        );
      }
    } catch (err) {
      if (activeTabIdRef.current === tabId) setFetchInfo({ ...info, loading: false });
      console.error('Fetch more failed:', err);
    }
  };

  return { requestChunk, dropBuffer, closeCursor, fetchMore };
}

export type CursorActions = ReturnType<typeof createCursorActions>;
