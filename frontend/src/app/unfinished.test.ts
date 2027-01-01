import { afterEach, describe, expect, it } from 'vitest';
import type { TabState } from '../tabs/tabs';
import type { ConnectionProfile } from '../types';
import { activeWork, startWork, trackWork } from '../utils/activeWork';
import { UnfinishedInput, nothingUnfinished, unfinishedWork } from './unfinished';

const conn = (id: string, level = 'development') =>
  ({ id, name: `DB ${id}`, environment: { level, primary_color: '#4CAF50' } }) as unknown as ConnectionProfile;

const tab = (id: string, patch: Partial<TabState> = {}): TabState =>
  ({
    id, name: `console_${id}`, sql: 'SELECT 1', connectionId: 'a', kind: 'sql', dirtyCells: {}, newRows: [], deletedRows: [], resultSlots: [],
    txPending: false, multiTxPending: {}, multiTargets: [], ...patch,
  }) as unknown as TabState;

const input = (patch: Partial<UnfinishedInput>): UnfinishedInput => ({
  tabs: [], connections: [conn('a'), conn('b', 'production')], runningTabs: {}, applyingTabId: null, work: [], ...patch,
});
const names = (items: { name: string }[]) => items.map((x) => x.name);
const cell = { original: { type: 'Int', value: 1 }, current: { type: 'Int', value: 2 } } as unknown as TabState['dirtyCells'][string];

describe('unfinishedWork', () => {
  it('finds nothing when only editor text is left', () => {
    expect(nothingUnfinished(unfinishedWork(input({ tabs: [tab('1'), tab('2')] })))).toBe(true);
  });

  it('finds every kind of unapplied change, in any tab and any stored result', () => {
    const slot = { dirtyCells: {}, newRows: [], deletedRows: [3] } as unknown as TabState['resultSlots'][number];
    const u = unfinishedWork(
      input({
        tabs: [tab('1', { dirtyCells: { '0_x': cell } }), tab('2', { newRows: [[]] }), tab('3', { deletedRows: [0] }), tab('4', { resultSlots: [slot] }), tab('5')],
      }),
    );
    expect(names(u.unapplied)).toEqual(['console_1.sql', 'console_2.sql', 'console_3.sql', 'console_4.sql']);
    expect(u.unapplied[0].envs).toEqual([{ label: 'DB a · development', color: '#4CAF50' }]);
    expect(nothingUnfinished(u)).toBe(false);
  });

  it('names the connections with uncommitted changes', () => {
    const multi = tab('2', { kind: 'multi', txPending: true, multiTargets: ['a', 'b'], multiTxPending: { a: false, b: true } });
    const u = unfinishedWork(input({ tabs: [tab('1', { txPending: true }), multi, tab('3')] }));
    expect(names(u.uncommitted)).toEqual(['console_1.sql', 'console_2.sql']);
    expect(u.uncommitted[1].envs.map((e) => e.label)).toEqual(['DB b · production']);
  });

  it('uses the name shown on the tab', () => {
    const table = tab('2', { kind: 'table', name: 'users', txPending: true });
    expect(names(unfinishedWork(input({ tabs: [tab('1', { txPending: true }), table] })).uncommitted)).toEqual(['console_1.sql', 'users']);
  });

  it('still reports an uncommitted tab whose connection is gone', () => {
    expect(unfinishedWork(input({ tabs: [tab('1', { txPending: true, connectionId: 'gone' })] })).uncommitted).toEqual([{ name: 'console_1.sql', envs: [] }]);
  });

  it('finds running queries, a running apply, exports and imports', () => {
    const u = unfinishedWork(
      input({
        tabs: [tab('1'), tab('2')],
        runningTabs: { '1': true },
        applyingTabId: '2',
        work: [{ kind: 'export', name: 'users.csv' }, { kind: 'import', name: 'c.json' }],
      }),
    );
    expect(u.running.map((x) => [x.kind, x.name])).toEqual([['run', 'console_1.sql'], ['apply', 'console_2.sql'], ['export', 'users.csv'], ['import', 'c.json']]);
  });

  it('does not say that a commit in progress will be rolled back', () => {
    const multi = tab('2', { kind: 'multi', txPending: true, multiTargets: ['a', 'b'], multiTxPending: { a: true, b: true } });
    const u = unfinishedWork(
      input({ tabs: [tab('1', { txPending: true }), multi], work: [{ kind: 'commit', sessionId: '1' }, { kind: 'commit', sessionId: '2::a' }] }),
    );
    expect(u.uncommitted.map((x) => [x.name, x.envs.map((e) => e.label)])).toEqual([['console_2.sql', ['DB b · production']]]);
    expect(u.running.map((x) => [x.kind, x.name, x.envs.map((e) => e.label)])).toEqual([
      ['commit', 'console_1.sql', ['DB a · development']],
      ['commit', 'console_2.sql', ['DB a · development']],
    ]);
  });
});

describe('activeWork', () => {
  afterEach(() => expect(activeWork()).toEqual([]));

  it('keeps two equal jobs apart', () => {
    const first = startWork({ kind: 'export', name: 'a.csv' });
    const second = startWork({ kind: 'export', name: 'a.csv' });
    first();
    first();
    expect(activeWork()).toHaveLength(1);
    second();
  });

  it('forgets a job when it fails', async () => {
    const job = trackWork({ kind: 'export', name: 'a.csv' }, Promise.reject(new Error('disk full')));
    expect(activeWork()).toHaveLength(1);
    await expect(job).rejects.toThrow('disk full');
  });
});
