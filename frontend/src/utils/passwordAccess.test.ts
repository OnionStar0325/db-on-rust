import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { KEEP_MS, PasswordAccess, deniedText, readDenied } from './passwordAccess';

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });

/** 가짜 서버: 확인할 때마다 새 토큰을 주고, 살아 있는 토큰에만 비밀번호를 준다 */
const fakeServer = () => {
  const s = {
    live: new Set<string>(),
    asked: 0,
    keeps: 0,
    refuse: null as string | null,
    /** 값이 있으면 확인 창이 떠 있는 것처럼 기다린다 */
    prompt: null as Promise<void> | null,
    lockFails: false,
    post: async (path: string, body: unknown): Promise<Response> => {
      const token = (body as { token?: string }).token ?? '';
      if (path.endsWith('/unlock')) {
        s.asked++;
        await s.prompt;
        if (s.refuse) return json({ code: s.refuse, detail: '' }, 403);
        const fresh = `t${s.asked}`;
        s.live.add(fresh);
        return json({ token: fresh });
      }
      if (path.endsWith('/keep')) {
        s.keeps++;
        return new Response(null, { status: 204 });
      }
      if (path.endsWith('/lock')) {
        if (s.lockFails) throw new Error('offline');
        s.live.delete(token);
        return new Response(null, { status: 204 });
      }
      if (!s.live.has(token)) return json({ code: 'locked', detail: '' }, 401);
      return json({ password: `pw of ${path.split('/')[3]}` });
    },
  };
  return s;
};

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

describe('PasswordAccess', () => {
  it('asks once and keeps access while switching connections', async () => {
    const s = fakeServer();
    const a = new PasswordAccess(s.post);
    expect(await a.reveal('one', 'ko')).toEqual({ kind: 'password', password: 'pw of one' });
    expect(await a.reveal('two', 'ko')).toEqual({ kind: 'password', password: 'pw of two' });
    expect(s.asked).toBe(1);
    a.close();
  });

  it('revokes the token on close and asks again afterwards', async () => {
    const s = fakeServer();
    const a = new PasswordAccess(s.post);
    await a.reveal('one', 'ko');
    a.close();
    expect(s.live.size).toBe(0);
    await a.reveal('one', 'ko');
    expect(s.asked).toBe(2);
    a.close();
  });

  it('forgets the token on close even when the server cannot be told', async () => {
    const s = fakeServer();
    s.lockFails = true;
    const a = new PasswordAccess(s.post);
    await a.reveal('one', 'ko');
    a.close();
    await vi.advanceTimersByTimeAsync(KEEP_MS * 3);
    expect(s.keeps).toBe(0);
    await a.reveal('one', 'ko');
    expect(s.asked).toBe(2);
  });

  it('discards a confirmation that arrives after closing', async () => {
    const s = fakeServer();
    let confirm = () => {};
    s.prompt = new Promise((r) => (confirm = r));
    const a = new PasswordAccess(s.post);
    const pending = a.reveal('one', 'ko');
    a.close();
    confirm();
    expect(await pending).toEqual({ kind: 'closed' });
    expect(s.live.size).toBe(0);
  });

  it('reports refusals and does not keep anything', async () => {
    const s = fakeServer();
    const a = new PasswordAccess(s.post);
    for (const code of ['canceled', 'failed', 'timeout', 'no_policy']) {
      s.refuse = code;
      expect(await a.reveal('one', 'ko')).toEqual({ kind: 'denied', denied: { code, detail: '' } });
    }
    s.refuse = null;
    expect((await a.reveal('one', 'ko')).kind).toBe('password');
    expect(s.asked).toBe(5);
    a.close();
  });

  it('asks again when the server has ended the token', async () => {
    const s = fakeServer();
    const a = new PasswordAccess(s.post);
    await a.reveal('one', 'ko');
    s.live.clear();
    expect((await a.reveal('one', 'ko')).kind).toBe('password');
    expect(s.asked).toBe(2);
    a.close();
  });

  it('tells the server that the window is open until it closes', async () => {
    const s = fakeServer();
    const a = new PasswordAccess(s.post);
    await a.reveal('one', 'ko');
    await vi.advanceTimersByTimeAsync(KEEP_MS * 3);
    expect(s.keeps).toBe(3);
    a.close();
    await vi.advanceTimersByTimeAsync(KEEP_MS * 3);
    expect(s.keeps).toBe(3);
  });
});

describe('denied messages', () => {
  const t = ((key: string) => key) as Parameters<typeof deniedText>[0];

  it('maps known codes and falls back for the rest', () => {
    expect(deniedText(t, { code: 'no_policy', detail: '' })).toBe('account.noPolicy');
    expect(deniedText(t, { code: 'unavailable', detail: 'LAError -7' })).toBe('account.unavailable (LAError -7)');
  });

  it('reads plain-text errors too', async () => {
    expect(await readDenied(new Response('forbidden host', { status: 403 }))).toEqual({ code: 'error', detail: 'forbidden host' });
  });
});
