import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

/** 메모리에 저장하는 가짜 서버와 localStorage. quota: localStorage 값 하나의 최대 글자 수 */
const setup = async (opts: { persist?: boolean; values?: Record<string, string>; files?: Record<string, string>; local?: Record<string, string>; quota?: number } = {}) => {
  const values = opts.values ?? {};
  const files = opts.files ?? {};
  const local = new Map(Object.entries(opts.local ?? {}));
  const puts: string[] = [];
  const ctl = { failTab: null as null | number | 'network', failRead: false };
  vi.stubGlobal('localStorage', {
    getItem: (k: string) => local.get(k) ?? null,
    setItem: (k: string, v: string) => {
      if (v.length > (opts.quota ?? 5_000_000)) throw new Error('QuotaExceededError');
      local.set(k, v);
    },
    removeItem: (k: string) => void local.delete(k),
  });
  vi.stubGlobal('window', { addEventListener: () => undefined });
  vi.stubGlobal('fetch', async (url: string, init?: { method?: string; body?: string }) => {
    if (url === '/api/client-state' && init?.method !== 'PUT') return Response.json({ persist: opts.persist ?? true, values: { ...values } });
    if (url === '/api/client-state') {
      Object.assign(values, JSON.parse(init!.body!));
      return new Response(null, { status: 204 });
    }
    if (url === '/api/tabs/read') {
      if (ctl.failRead) return new Response('disk error', { status: 500 });
      const { ids } = JSON.parse(init!.body!) as { ids: string[] };
      return Response.json(Object.fromEntries(ids.filter((id) => id in files).map((id) => [id, files[id]])));
    }
    const id = url.replace('/api/tabs/', '');
    puts.push(id);
    if (ctl.failTab === 'network') throw new TypeError('Failed to fetch');
    if (ctl.failTab) return new Response('nope', { status: ctl.failTab });
    files[id] = init!.body!;
    return new Response(null, { status: 204 });
  });
  vi.resetModules();
  const client = await import('../utils/clientState');
  const bodies = await import('./tabFiles');
  const tabs = await import('./tabs');
  await client.hydrateClientState();
  await bodies.hydrateTabBodies([0, 0]);
  const problems: { kind: string; detail: string }[] = [];
  client.onSaveProblem((p) => problems.push(p));
  return { values, files, local, puts, ctl, problems, client, bodies, tabs };
};

const tab = (m: Awaited<ReturnType<typeof setup>>, id: string, sql: string) => ({ ...m.tabs.createTab(id, sql, null), id });
const legacy = (tabs: object[]) => JSON.stringify({ tabs, activeId: 'tab-a' });

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('tab files', () => {
  it('restores a tab larger than every previous limit after a restart', async () => {
    const m = await setup();
    const big = '-- 사원\n'.repeat(2_000_000);
    m.tabs.persistTabs([tab(m, 'tab-a', big), tab(m, 'tab-b', 'SELECT 2'), tab(m, 'tab-c', '')], 'tab-b');
    await m.client.flushClientState();
    expect(Object.keys(m.files).sort()).toEqual(['tab-a', 'tab-b']);
    expect(m.values['dbms.tabs.v2'].length).toBeLessThan(2000);
    expect(m.problems).toEqual([]);

    // 데스크톱 재시작: 포트가 바뀌어 localStorage 는 비어 있다
    const again = await setup({ values: m.values, files: m.files });
    const loaded = again.tabs.loadInitialTabs('default');
    expect(loaded.persisted).toBe(true);
    expect(loaded.activeId).toBe('tab-b');
    expect(loaded.tabs.map((x) => x.sql === big || x.sql)).toEqual([true, 'SELECT 2', '']);
    // 바뀌지 않은 탭은 다시 보내지 않는다
    again.tabs.persistTabs(loaded.tabs, 'tab-b');
    await again.client.flushClientState();
    expect(again.puts).toEqual([]);
  });

  it('sends only the changed tab', async () => {
    const m = await setup();
    const a = tab(m, 'tab-a', 'A');
    const b = tab(m, 'tab-b', 'B');
    m.tabs.persistTabs([a, b], 'tab-a');
    await vi.advanceTimersByTimeAsync(300);
    m.tabs.persistTabs([a, { ...b, sql: 'B2' }], 'tab-a');
    await vi.advanceTimersByTimeAsync(300);
    expect(m.puts).toEqual(['tab-a', 'tab-b', 'tab-b']);
    expect(m.files['tab-b']).toBe('B2');
  });

  it('saves a large tab at most once per interval, and at once when closing', async () => {
    const m = await setup();
    const text = 'x'.repeat(1_000_001);
    for (let i = 0; i < 4; i++) {
      m.tabs.persistTabs([tab(m, 'tab-a', text + i)], 'tab-a');
      await vi.advanceTimersByTimeAsync(1000);
    }
    expect(m.puts).toEqual([]);
    await vi.advanceTimersByTimeAsync(1500);
    expect(m.puts).toEqual(['tab-a']);
    expect(m.files['tab-a'].endsWith('3')).toBe(true);
    m.tabs.persistTabs([tab(m, 'tab-a', text + 'end')], 'tab-a');
    await m.client.flushClientState();
    expect(m.files['tab-a'].endsWith('end')).toBe(true);
  });

  it('moves the previous format to files and keeps it as a backup', async () => {
    const old = legacy([{ id: 'tab-a', name: 'console', sql: 'SELECT 1', connectionId: null, lastUsed: 1, cursor: [3, 0, 3] }]);
    const m = await setup({ values: { 'dbms.tabs.v1': old } });
    const { tabs } = m.tabs.loadInitialTabs('default');
    expect(tabs[0].sql).toBe('SELECT 1');
    expect(tabs[0].selection).toEqual({ offset: 3, start: 0, end: 3, selectedText: 'SEL' });
    m.tabs.persistTabs([{ ...tabs[0], sql: 'SELECT 2' }], 'tab-a');
    await m.client.flushClientState();
    expect(m.files['tab-a']).toBe('SELECT 2');
    expect(m.values['dbms.tabs.v1']).toBe(old);

    const again = await setup({ values: m.values, files: m.files });
    expect(again.tabs.loadInitialTabs('default').tabs[0].sql).toBe('SELECT 2');
  });

  it('restores a previous-format value that does not fit in localStorage', async () => {
    const sql = 'x'.repeat(300);
    const m = await setup({ values: { 'dbms.tabs.v1': legacy([{ id: 'tab-a', name: 'c', sql, connectionId: null, lastUsed: 1 }]) }, quota: 100 });
    expect(m.tabs.loadInitialTabs('default').tabs[0].sql).toBe(sql);
  });

  it('keeps the inline format in localStorage when the server does not store files', async () => {
    const m = await setup({ persist: false });
    m.tabs.persistTabs([tab(m, 'tab-a', 'SELECT 1')], 'tab-a');
    await m.client.flushClientState();
    expect(m.puts).toEqual([]);
    expect(JSON.parse(m.local.get('dbms.tabs.v1')!).tabs[0].sql).toBe('SELECT 1');
    expect(m.tabs.loadInitialTabs('default').tabs[0].sql).toBe('SELECT 1');
  });

  it('reports once when localStorage is full', async () => {
    const m = await setup({ persist: false, quota: 500 });
    for (const n of [600, 700]) m.tabs.persistTabs([tab(m, 'tab-a', 'x'.repeat(n))], 'tab-a');
    expect(m.problems).toHaveLength(1);
    m.tabs.persistTabs([tab(m, 'tab-a', 'x')], 'tab-a');
    m.tabs.persistTabs([tab(m, 'tab-a', 'x'.repeat(600))], 'tab-a');
    expect(m.problems).toHaveLength(2);
  });

  it('reports a rejected tab, still saves the others, and does not resend it unchanged', async () => {
    const m = await setup();
    m.ctl.failTab = 413;
    const a = tab(m, 'tab-a', 'too big');
    m.tabs.persistTabs([a], 'tab-a');
    await vi.advanceTimersByTimeAsync(300);
    expect(m.problems.map((p) => p.detail)).toEqual(['tab-a.sql: HTTP 413 nope']);
    m.ctl.failTab = null;
    m.tabs.persistTabs([a, tab(m, 'tab-b', 'B')], 'tab-a');
    await vi.advanceTimersByTimeAsync(20_000);
    expect(m.puts).toEqual(['tab-a', 'tab-b']);
  });

  it('retries after a connection failure and reports only a repeated one', async () => {
    const m = await setup();
    m.ctl.failTab = 'network';
    m.tabs.persistTabs([tab(m, 'tab-a', 'A')], 'tab-a');
    await vi.advanceTimersByTimeAsync(300);
    expect(m.problems).toEqual([]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(m.problems.map((p) => p.detail)).toEqual(['tab-a.sql: TypeError: Failed to fetch']);
    m.ctl.failTab = null;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(m.files['tab-a']).toBe('A');
  });

  it('does not overwrite saved tabs when their contents cannot be read', async () => {
    const m = await setup();
    m.tabs.persistTabs([tab(m, 'tab-a', 'A')], 'tab-a');
    await m.client.flushClientState();
    const before = JSON.stringify([m.values, m.files]);

    vi.useRealTimers();
    const values = { ...m.values };
    const files = { ...m.files };
    // 읽기만 실패하는 서버
    const failing = await setup({ values, files: new Proxy(files, { has: () => { throw new Error('io'); } }) });
    expect(failing.problems[0].kind).toBe('load');
    const { tabs } = failing.tabs.loadInitialTabs('default');
    failing.tabs.persistTabs([{ ...tabs[0], sql: 'typed' }], tabs[0].id);
    await failing.client.flushClientState();
    expect(JSON.stringify([values, files])).toBe(before);
  });
});
