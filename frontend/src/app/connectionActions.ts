import type { DataSourceInput } from '../components/DataSourceModal';
import { dropAllCursors } from '../tabs/resultSlots';
import { envBadgeOf, tabLabelOf } from './helpers';
import { multiSessionId, tabIdOfSession } from '../tabs/tabs';
import type { ConnectionProfile, DatabaseKind } from '../types';
import { postJson } from '../utils/api';
import type { LayoutItem } from '../utils/groups';
import type { AppState } from './state';
import type { TabActions } from './tabActions';
import type { TxActions } from './txActions';
import { localizeServerNote } from '../utils/serverNotes';

/** 접속(Data Source) 관리: 저장/삭제/테스트/순서 변경, 접속 끊기 */
export function createConnectionActions(
  s: AppState & Pick<TxActions, 'mergeMultiPending' | 'dropSessionCursor'> & Pick<TabActions, 'selectConnection' | 'syncedTabs'>,
) {
  const {
    t, message, tabsRef, setTabs, connections, setConnections, currentConnection, setCurrentConnection, setConnectionGroups,
    activeTabId, log, setPoolTick, mergeMultiPending, dropSessionCursor, selectConnection, syncedTabs,
  } = s;

  const handleSaveDataSource = async (input: DataSourceInput, id: string | null): Promise<ConnectionProfile | string> => {
    try {
      const res = await fetch(id ? `/api/connections/${id}` : '/api/connections', {
        method: id ? 'PUT' : 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(input),
      });
      if (!res.ok) return localizeServerNote(await res.text(), t) || t('ds.errSave', { status: res.status });
      const saved: ConnectionProfile = await res.json();
      setConnections((prev) => (id ? prev.map((c) => (c.id === saved.id ? saved : c)) : [...prev, saved]));
      if (!id) selectConnection(saved);
      else if (currentConnection?.id === id) setCurrentConnection(saved);
      fetch('/api/connection-groups').then((r) => (r.ok ? r.json() : null)).then((g) => g && setConnectionGroups(g)).catch(() => undefined);
      return saved;
    } catch (err) {
      return String(err);
    }
  };

  // 서버의 접속 목록을 다시 읽는다 (가져오기 등). 현재 접속이 사라졌으면 첫 접속으로.
  const reloadConnections = async () => {
    try {
      const res = await fetch('/api/connections');
      if (!res.ok) return;
      const list: ConnectionProfile[] = await res.json();
      setConnections(list);
      // 현재 접속은 최신 프로필로 갱신 (그룹 등), 사라졌으면 첫 접속으로
      setCurrentConnection(list.find((c) => c.id === currentConnection?.id) ?? list[0] ?? null);
      const g = await fetch('/api/connection-groups');
      if (g.ok) setConnectionGroups(await g.json());
    } catch (err) {
      console.error('Failed to reload connections:', err);
    }
  };

  // 그룹 순서와 접속의 그룹/순서 저장 (드래그앤드롭, 그룹 이름 변경/삭제)
  const saveLayout = async (groups: string[], items: LayoutItem[]) => {
    // 화면을 먼저 바꿔 드래그 반응을 즉시 보여 주고, 서버 결과로 다시 맞춘다
    const order = new Map(items.map((it, i) => [it.id, i]));
    setConnectionGroups(groups);
    setConnections((prev) =>
      [...prev]
        .map((c) => {
          const it = items.find((x) => x.id === c.id);
          return it ? { ...c, group: it.group } : c;
        })
        .sort((a, b) => (order.get(a.id) ?? 1e9) - (order.get(b.id) ?? 1e9)),
    );
    try {
      const res = await fetch('/api/connections/layout', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ groups, items }),
      });
      if (res.ok) setConnectionGroups(await res.json());
    } finally {
      reloadConnections();
    }
  };

  // 캐시 대상 스키마만 바꿔서 접속 프로필 저장 (오류 메시지 또는 null)
  const saveCacheSchemas = async (list: string[]): Promise<string | null> => {
    if (!currentConnection) return null;
    const lv = currentConnection.environment.level;
    const res = await handleSaveDataSource(
      {
        name: currentConnection.name,
        level: typeof lv === 'string' ? lv : lv.custom,
        connection_url: currentConnection.connection_url,
        read_only: currentConnection.read_only,
        cache_schemas: list,
        group: currentConnection.group ?? '',
        shared_cache: currentConnection.shared_cache ?? '',
        pool_max: currentConnection.pool_max ?? null,
        pool_idle_secs: currentConnection.pool_idle_secs ?? null,
        manual_commit: !!currentConnection.manual_commit,
        warn_nolock: !!currentConnection.warn_nolock,
        save_password: currentConnection.save_password !== false,
      },
      currentConnection.id,
    );
    return typeof res === 'string' ? res : null;
  };

  const handleDeleteDataSource = async (id: string) => {
    const res = await fetch(`/api/connections/${id}`, { method: 'DELETE' });
    if (!res.ok) return;
    const rest = connections.filter((c) => c.id !== id);
    setConnections(rest);

    // 접속을 삭제해도 탭(SQL)은 유지하고 접속만 해제한다
    // 그 접속의 수동 커밋 세션은 서버가 닫는다 (커밋하지 않은 변경은 롤백)
    const base = syncedTabs().map((x) => {
      // 멀티 탭: 삭제된 접속의 세션은 서버가 닫았으므로 대기 표시만 지운다 (대상 목록에서는 보이지 않게 된다)
      if (x.kind === 'multi') return id in x.multiTxPending ? mergeMultiPending(x, { [id]: false }) : x;
      return x.connectionId === id ? { ...x, connectionId: null, txPending: false } : x;
    });
    if (currentConnection?.id === id) selectConnection(rest[0] ?? null, base);
    else setTabs(base);
  };

  // 접속 테스트: 기존 execute API로 경량 쿼리 실행
  const handleTestDataSource = async (kind: DatabaseKind, url: string): Promise<string | null> => {
    const sql = kind === 'oracle' ? 'SELECT 1 FROM DUAL' : 'SELECT 1';
    try {
      // 접속 테스트는 커넥션 풀을 거치지 않고 실제로 새로 연결해 본다
      const res = await postJson('/api/query/execute', { targets: [{ id: 'test', kind, connection_url: url, sql }], no_pool: true });
      if (!res.ok) return t('ds.errServer', { status: res.status });
      const data = await res.json();
      const o = data.outcomes?.[0];
      return o?.success ? null : o?.error ? localizeServerNote(o.error, t) : t('ds.errUnknown');
    } catch (err) {
      return String(err);
    }
  };

  // 접속 끊기: 풀 연결, 수동 커밋 세션, 결과 커서를 닫는다. 다음 실행 때 다시 연결한다.
  // 커밋하지 않은 변경이 있거나 실행 중인 세션이 있으면 확인을 받고 강제로 끊는다 (변경은 롤백).
  const disconnectConnection = async (conn: ConnectionProfile) => {
    type DisconnectResponse = { disconnected: boolean; pending_sessions: string[]; busy_sessions: string[]; closed_sessions: string[] };
    const request = async (force: boolean): Promise<DisconnectResponse | null> => {
      try {
        const res = await postJson('/api/pool/disconnect', { connection_url: conn.connection_url, force });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return (await res.json()) as DisconnectResponse;
      } catch (err) {
        message.error(t('conn.disconnectFailed', { name: conn.name }), String(err));
        return null;
      }
    };
    let r = await request(false);
    if (!r) return;
    if (!r.disconnected) {
      const ids = [...r.pending_sessions, ...r.busy_sessions];
      const owners = ids.map(tabIdOfSession);
      const names = tabsRef.current.filter((x) => owners.includes(x.id)).map(tabLabelOf);
      const env = typeof conn.environment.level === 'string' ? conn.environment.level.toUpperCase() : conn.environment.level.custom;
      if (!(await message.confirm({ message: t('conn.confirmDisconnect', { name: conn.name, env, tabs: names.join(', ') || ids.join(', ') }), envs: [envBadgeOf(conn)], danger: true }))) return;
      r = await request(true);
      if (!r || !r.disconnected) return;
    }
    const closed = r.closed_sessions;
    if (closed.length > 0)
      setTabs((prev) =>
        prev.map((x) => {
          if (x.kind === 'multi') {
            const gone = x.multiTargets.filter((c) => closed.includes(multiSessionId(x.id, c)));
            return gone.length > 0 ? mergeMultiPending(x, Object.fromEntries(gone.map((c) => [c, false]))) : x;
          }
          return closed.includes(x.id) && x.txPending ? { ...x, txPending: false } : x;
        }),
      );
    // 이 접속의 결과 커서도 닫혔으므로 더 불러오기를 끈다
    if (currentConnection?.connection_url === conn.connection_url) dropSessionCursor(true);
    // 같은 접속의 다른 탭 결과 그리드도 (활성 탭은 위에서)
    setTabs((prev) =>
      prev.map((x) => (x.id !== activeTabId && x.kind !== 'multi' && x.connectionId === conn.id ? dropAllCursors(x).tab : x)),
    );
    log({ kind: 'query', sql: `-- ${t('conn.disconnected', { name: conn.name })}` });
    setPoolTick((n) => n + 1);
  };

  return {
    handleSaveDataSource, reloadConnections, saveLayout, saveCacheSchemas, handleDeleteDataSource, handleTestDataSource,
    disconnectConnection,
  };
}

export type ConnectionActions = ReturnType<typeof createConnectionActions>;
