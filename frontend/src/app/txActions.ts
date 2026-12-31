import { multiSessionId } from '../tabs/tabs';
import type { TabState } from '../tabs/tabs';
import { dropStoredCursors, isSessionCursor } from '../tabs/resultSlots';
import type { TxMode } from '../types';
import { postJson } from '../utils/api';
import { localizeServerNote } from '../utils/serverNotes';
import { startWork } from '../utils/activeWork';
import type { CursorActions } from './cursorActions';
import { envBadgeOf, envNameOf, txModeOf } from './helpers';
import type { AppState, TxResponse } from './state';

// ---- 트랜잭션 모드 (탭별). 수동 커밋 탭은 서버의 전용 세션(세션 ID = 탭 ID)을 쓴다.
export function createTxActions(s: AppState & Pick<CursorActions, 'dropBuffer'>) {
  const { t, message, tabs, setTabs, activeTabId, currentConnection, fetchInfo, setFetchInfo, log, multiTargetsOf, dropBuffer } = s;

  const setTabTx = (id: string, patch: Partial<Pick<TabState, 'txMode' | 'txPending'>>) =>
    setTabs((prev) => prev.map((x) => (x.id === id ? { ...x, ...patch } : x)));

  const txRequest = async (action: 'commit' | 'rollback' | 'close', body: Record<string, unknown>): Promise<TxResponse> => {
    // 커밋하는 동안 앱을 닫으면 반영됐는지 알 수 없다: 닫기 확인에 실행 중인 작업으로 넣는다
    const commits = action === 'commit' || (action === 'close' && body.commit === true);
    const endWork = commits ? startWork({ kind: 'commit', sessionId: String(body.session_id) }) : null;
    try {
      const res = await postJson(`/api/tx/${action}`, body);
      if (!res.ok) return { open: true, pending: true, error: `HTTP ${res.status}` };
      const r = (await res.json()) as TxResponse;
      return r.error ? { ...r, error: localizeServerNote(r.error, t) } : r;
    } catch (err) {
      return { open: true, pending: true, error: String(err) };
    } finally {
      endWork?.();
    }
  };

  // 커밋/롤백하면 세션의 결과 커서도 닫히므로 더 불러오기를 끈다. 보관 중인 결과 그리드도 같다.
  // 자동 커밋으로 연 풀 커서는 세션과 상관없이 계속 읽을 수 있으므로 남긴다 (all: 접속을 끊어 모든 커서가 닫힌 경우)
  const dropSessionCursor = (all = false) => {
    if (fetchInfo.cursorId && (all || isSessionCursor(fetchInfo.cursorId))) {
      dropBuffer(fetchInfo.cursorId);
      setFetchInfo({ cursorId: null, hasMore: false, loading: false });
    }
    const cur = tabs.find((x) => x.id === activeTabId);
    if (!cur) return;
    const { tab, closeCursors } = dropStoredCursors(cur, !all);
    if (closeCursors.length === 0) return;
    closeCursors.forEach(dropBuffer);
    setTabs((prev) => prev.map((x) => (x.id === cur.id ? { ...x, resultSlots: tab.resultSlots } : x)));
  };

  // ---- 멀티 DB 탭 수동 커밋: 대상마다 세션(탭 ID::접속 ID)을 따로 연다. DB 사이에 원자적 커밋은 없다.
  /** 대상별 대기 변경 여부를 합쳐 넣고 txPending(하나라도 대기)을 다시 계산 */
  const mergeMultiPending = (x: TabState, patch: Record<string, boolean>): TabState => {
    const multiTxPending = { ...x.multiTxPending, ...patch };
    return { ...x, multiTxPending, txPending: Object.values(multiTxPending).some(Boolean) };
  };
  const setMultiPending = (tabId: string, patch: Record<string, boolean>) =>
    setTabs((prev) => prev.map((x) => (x.id === tabId ? mergeMultiPending(x, patch) : x)));

  /**
   * 멀티 탭 커밋/롤백: 대기 변경이 있는 대상 모두에 보낸다. 일부가 실패하면 그 대상은 대기 상태로 남고 실패 목록을 알린다
   * (이미 커밋된 대상은 되돌릴 수 없다).
   */
  const endMultiTx = async (tab: TabState, action: 'commit' | 'rollback') => {
    const targets = multiTargetsOf(tab).filter((c) => tab.multiTxPending[c.id]);
    if (targets.length === 0) return;
    if (action === 'commit') {
      const guarded = targets.filter((c) => c.environment.require_confirmation_for_dml);
      if (guarded.length > 0) {
        const env = guarded.map((c) => `${c.name} (${envNameOf(c)})`).join(', ');
        if (!(await message.confirm({ message: t('tx.confirmMultiCommit', { env, n: targets.length }), envs: guarded.map(envBadgeOf) }))) return;
      }
    }
    const results = await Promise.all(
      targets.map(async (c) => ({ c, r: await txRequest(action, { session_id: multiSessionId(tab.id, c.id) }) })),
    );
    const failed = results.filter(({ r }) => r.error);
    for (const { c, r } of results) {
      if (r.error) log({ kind: 'error', sql: `-- [${c.name}]\n${action.toUpperCase()}`, error: r.error });
      else log({ kind: 'query', sql: `-- [${c.name}]\n${action.toUpperCase()}` });
    }
    setMultiPending(tab.id, Object.fromEntries(results.map(({ c, r }) => [c.id, r.open && r.pending])));
    if (failed.length > 0) {
      message.error(
        t(action === 'commit' ? 'tx.multiCommitFailed' : 'tx.multiRollbackFailed', {
          names: failed.map(({ c }) => c.name).join(', '),
          ok: results.length - failed.length,
          n: results.length,
        }),
        failed.map(({ c, r }) => `[${c.name}] ${r.error}`).join('\n'),
      );
    }
  };

  /** 멀티 탭을 자동 커밋으로: 대기 변경은 커밋하고 세션을 닫는다. 커밋에 실패한 대상이 있으면 수동 모드를 유지한다 */
  const multiToAuto = async (tab: TabState) => {
    const targets = multiTargetsOf(tab);
    if (tab.txPending) {
      if (!(await message.confirm({ message: t('tx.confirmAuto'), envs: targets.map(envBadgeOf) }))) return;
      const pendingTargets = targets.filter((c) => tab.multiTxPending[c.id]);
      const guarded = pendingTargets.filter((c) => c.environment.require_confirmation_for_dml);
      if (guarded.length > 0) {
        const env = guarded.map((c) => `${c.name} (${envNameOf(c)})`).join(', ');
        if (!(await message.confirm({ message: t('tx.confirmMultiCommit', { env, n: pendingTargets.length }), envs: guarded.map(envBadgeOf) }))) return;
      }
    }
    const results = await Promise.all(
      targets.map(async (c) => ({
        c,
        r: await txRequest('close', { session_id: multiSessionId(tab.id, c.id), commit: !!tab.multiTxPending[c.id] }),
      })),
    );
    const failed = results.filter(({ r }) => r.error);
    for (const { c, r } of results) {
      if (!tab.multiTxPending[c.id]) continue;
      if (r.error) log({ kind: 'error', sql: `-- [${c.name}]\nCOMMIT`, error: r.error });
      else log({ kind: 'query', sql: `-- [${c.name}]\nCOMMIT` });
    }
    if (failed.length > 0) {
      setMultiPending(tab.id, Object.fromEntries(results.map(({ c, r }) => [c.id, r.open && r.pending])));
      message.error(
        t('tx.multiCommitFailed', { names: failed.map(({ c }) => c.name).join(', '), ok: results.length - failed.length, n: results.length }),
        failed.map(({ c, r }) => `[${c.name}] ${r.error}`).join('\n'),
      );
      return;
    }
    setTabs((prev) => prev.map((x) => (x.id === tab.id ? { ...x, txMode: 'auto', txPending: false, multiTxPending: {} } : x)));
  };

  const endTx = async (action: 'commit' | 'rollback') => {
    const multiTab = tabs.find((x) => x.id === activeTabId && x.kind === 'multi');
    if (multiTab) {
      await endMultiTx(multiTab, action);
      return;
    }
    const id = activeTabId;
    const r = await txRequest(action, { session_id: id });
    dropSessionCursor();
    if (r.error) {
      message.error(t(action === 'commit' ? 'tx.commitFailed' : 'tx.rollbackFailed'), r.error);
      log({ kind: 'error', sql: action.toUpperCase(), error: r.error });
    } else {
      log({ kind: 'query', sql: action.toUpperCase() });
    }
    setTabTx(id, { txPending: r.pending });
  };

  const changeTxMode = async (mode: TxMode) => {
    const tab = tabs.find((x) => x.id === activeTabId);
    if (!tab || txModeOf(tab, currentConnection) === mode) return;
    if (mode === 'manual') {
      setTabTx(tab.id, { txMode: 'manual' });
      return;
    }
    if (tab.kind === 'multi') {
      await multiToAuto(tab);
      return;
    }
    // 자동 커밋으로: 남은 변경은 커밋하고 세션을 닫는다 (커밋이 실패하면 수동 모드 유지)
    if (tab.txPending) {
      if (!(await message.confirm({ message: t('tx.confirmAuto'), envs: currentConnection ? [envBadgeOf(currentConnection)] : undefined }))) return;
      const r = await txRequest('close', { session_id: tab.id, commit: true });
      dropSessionCursor();
      if (r.error) {
        message.error(t('tx.commitFailed'), r.error);
        log({ kind: 'error', sql: 'COMMIT', error: r.error });
        setTabTx(tab.id, { txPending: r.pending });
        return;
      }
      log({ kind: 'query', sql: 'COMMIT' });
    } else {
      await txRequest('close', { session_id: tab.id });
      dropSessionCursor();
    }
    setTabTx(tab.id, { txMode: 'auto', txPending: false });
  };

  return { setTabTx, txRequest, dropSessionCursor, mergeMultiPending, setMultiPending, endMultiTx, multiToAuto, endTx, changeTxMode };
}

export type TxActions = ReturnType<typeof createTxActions>;
