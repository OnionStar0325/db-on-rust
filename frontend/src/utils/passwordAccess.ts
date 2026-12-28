import type { MessageKey, TFunction } from '../i18n';
import { postJson } from './api';

/** 서버가 거절한 이유 (db-server account.rs 의 Denied) */
export interface Denied {
  code: string;
  detail: string;
}

/** 거절 응답 읽기. 서버가 보낸 형식이 아니면 상태 코드만 남긴다 */
export const readDenied = async (res: Response): Promise<Denied> => {
  const text = await res.text().catch(() => '');
  try {
    const d = JSON.parse(text) as Partial<Denied>;
    if (typeof d.code === 'string') return { code: d.code, detail: d.detail ?? '' };
  } catch {
    /* JSON 이 아님 */
  }
  return { code: 'error', detail: text || `HTTP ${res.status}` };
};

const DENIED_KEYS: Record<string, MessageKey> = {
  canceled: 'account.canceled',
  failed: 'account.failed',
  timeout: 'account.timeout',
  busy: 'account.busy',
  web: 'account.web',
  no_password: 'account.noPassword',
  no_account_password: 'account.noAccountPassword',
  no_policy: 'account.noPolicy',
  no_agent: 'account.noAgent',
};

export const deniedText = (t: TFunction, d: Denied): string => {
  const text = t(DENIED_KEYS[d.code] ?? 'account.unavailable');
  return d.detail ? `${text} (${d.detail})` : text;
};

/** 비밀번호를 받았거나, 거절되었거나, 기다리는 동안 창이 닫혔다(closed) */
export type RevealResult = { kind: 'password'; password: string } | { kind: 'denied'; denied: Denied } | { kind: 'closed' };

/** 창이 열려 있음을 알리는 주기. 서버는 5분 동안 알림이 없으면 토큰을 끝낸다 */
export const KEEP_MS = 60_000;

/**
 * 접속 관리 창이 열려 있는 동안의 저장된 비밀번호 보기.
 * 처음 볼 때 서버가 OS 계정을 확인하고 토큰을 준다. 토큰은 여기(메모리)에만 두고 창을 닫으면(close) 서버의 것과 함께 버린다.
 */
export class PasswordAccess {
  private token: string | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;
  /** 닫을 때마다 늘어난다: 닫기 전에 시작한 요청의 결과를 가려낸다 */
  private epoch = 0;

  constructor(private readonly post: (path: string, body: unknown) => Promise<Response> = postJson) {}

  async reveal(connectionId: string, lang: string): Promise<RevealResult> {
    const epoch = this.epoch;
    try {
      // 토큰이 서버에서 끝났으면(절전 등) 한 번만 다시 확인한다
      for (let retry = 0; ; retry++) {
        if (!this.token) {
          const res = await this.post('/api/connections/unlock', { lang });
          if (!res.ok) return this.epoch === epoch ? { kind: 'denied', denied: await readDenied(res) } : { kind: 'closed' };
          const { token } = (await res.json()) as { token: string };
          if (this.epoch !== epoch) {
            // 확인하는 동안 창을 닫음: 늦게 온 토큰을 쓰지 않고 버린다
            this.revoke(token);
            return { kind: 'closed' };
          }
          this.hold(token);
        }
        const res = await this.post(`/api/connections/${encodeURIComponent(connectionId)}/reveal-password`, { token: this.token });
        if (this.epoch !== epoch) return { kind: 'closed' };
        if (res.ok) {
          const { password } = (await res.json()) as { password: string };
          return this.epoch === epoch ? { kind: 'password', password } : { kind: 'closed' };
        }
        const denied = await readDenied(res);
        if (this.epoch !== epoch) return { kind: 'closed' };
        if (denied.code !== 'locked') return { kind: 'denied', denied };
        this.drop();
        if (retry > 0) return { kind: 'denied', denied };
      }
    } catch (e) {
      return this.epoch === epoch ? { kind: 'denied', denied: { code: 'error', detail: String(e) } } : { kind: 'closed' };
    }
  }

  close(): void {
    this.epoch++;
    const token = this.token;
    this.drop();
    if (token) this.revoke(token);
  }

  private hold(token: string) {
    this.token = token;
    this.timer = setInterval(() => void this.post('/api/connections/unlock/keep', { token }).catch(() => undefined), KEEP_MS);
  }

  private drop() {
    this.token = null;
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
  }

  /** 실패해도 서버의 토큰은 알림이 끊겨 스스로 끝난다 */
  private revoke(token: string) {
    void this.post('/api/connections/lock', { token }).catch(() => undefined);
  }
}
