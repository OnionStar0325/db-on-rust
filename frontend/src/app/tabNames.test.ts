import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TabState } from '../tabs/tabs';
import type { ConnectionProfile } from '../types';

const conn = { id: 'a', name: 'DB a', connection_url: 'sqlite:a', environment: { level: 'development', primary_color: '#4CAF50' } } as unknown as ConnectionProfile;

/** 확인 창을 모두 거절하는 화면. 확인 창의 문구는 `키 {값}` 으로 모은다 */
const setup = async (patch: Partial<TabState>[], state: object = {}) => {
  const { createTab } = await import('../tabs/tabs');
  const { createTabActions } = await import('./tabActions');
  const { createConnectionActions } = await import('./connectionActions');
  const tabs = patch.map((p, i): TabState => ({ ...createTab('console', 'SELECT 1', 'a'), id: `t${i}`, ...p }));
  const asked: string[] = [];
  const s = {
    t: (key: string, v?: object) => `${key} ${JSON.stringify(v)}`,
    message: { confirm: async (m: { message: string }) => (asked.push(m.message), false) },
    tabs, tabsRef: { current: tabs }, activeTabId: 'none', connections: [conn], currentConnection: null,
    runConfirmedRef: { current: false }, tabActionsRef: { current: null }, abortOf: () => null, ...state,
  };
  return { asked, tabActions: createTabActions(s as never), connectionActions: createConnectionActions(s as never) };
};

beforeEach(() => {
  vi.stubGlobal('window', { addEventListener: () => undefined });
  vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => undefined, removeItem: () => undefined });
});
afterEach(() => vi.unstubAllGlobals());

describe('tab names in confirmations', () => {
  it('closing a tab', async () => {
    const { asked, tabActions } = await setup([{ newRows: [[]] }, { txPending: true }, { name: 'users', kind: 'table', txPending: true }]);
    await tabActions.closeTabs(['t0', 't1', 't2']);
    expect(asked).toEqual(['tab.confirmClose {"name":"console.sql"}', 'tx.confirmCloseTab {"name":"console.sql"}', 'tx.confirmCloseTab {"name":"users"}']);
  });

  it('cancelling a running query', async () => {
    const { asked, tabActions } = await setup([{}], { activeTabId: 't0', isRunning: true });
    await tabActions.closeTabs(['t0']);
    expect(asked).toEqual(['run.cancelOnSwitch {"name":"console.sql"}']);
  });

  it('disconnecting', async () => {
    const answer = { disconnected: false, pending_sessions: ['t0'], busy_sessions: ['t1::a'], closed_sessions: [] };
    vi.stubGlobal('fetch', async () => Response.json(answer));
    const { asked, connectionActions } = await setup([{}, { name: 'multi', kind: 'multi' }]);
    await connectionActions.disconnectConnection(conn);
    expect(asked).toEqual(['conn.confirmDisconnect {"name":"DB a","env":"DEVELOPMENT","tabs":"console.sql, multi.sql"}']);
  });
});
