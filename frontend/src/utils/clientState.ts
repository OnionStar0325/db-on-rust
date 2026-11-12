/**
 * 화면 상태(에디터 탭, 설정, 언어)를 서버 데이터 폴더에도 보관한다.
 *
 * 데스크톱 앱은 실행할 때마다 내장 서버 포트(= 페이지 origin)가 바뀌어 localStorage 가 비어 버린다.
 * 그래서 시작할 때 서버 파일(client-state.json)의 값을 localStorage 로 먼저 채우고(hydrate),
 * 이후 이 키들에 쓰는 값은 서버에도 보낸다. 기존 코드는 그대로 localStorage 에서 읽는다.
 * 서버의 파일 저장이 꺼져 있으면(웹 빌드 기본) 아무 것도 하지 않고 localStorage 만 쓴다.
 */

/** 서버에도 보관하는 키 */
export const SYNCED_KEYS = ['dbms.tabs.v1', 'dbms.settings.v1', 'dbms.lang'] as const;

let enabled = false;
const pending = new Map<string, string | null>();
let timer: ReturnType<typeof setTimeout> | null = null;
let inflight: Promise<void> = Promise.resolve();
/** 저장 직전에 실행할 작업 (예: 디바운스 중인 탭 저장을 즉시 반영) */
const beforeFlush = new Set<() => void>();

const isSynced = (key: string) => (SYNCED_KEYS as readonly string[]).includes(key);

/** 시작 시 한 번: 서버에 저장된 값을 localStorage 로 복원한다. 실패해도 그대로 진행. */
export const hydrateClientState = async (timeoutMs = 3000): Promise<void> => {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const res = await fetch('/api/client-state', { signal: controller.signal });
    if (!res.ok) return;
    const data: { persist: boolean; values: Record<string, string> } = await res.json();
    if (!data.persist) return;
    enabled = true;
    for (const key of SYNCED_KEYS) {
      const server = data.values[key];
      if (typeof server === 'string') {
        try {
          localStorage.setItem(key, server);
        } catch {
          /* 저장 불가 환경 */
        }
      } else {
        // 서버에는 없고 브라우저에만 있는 값(파일 저장을 켜기 전 상태)은 서버로 올린다
        let local: string | null = null;
        try {
          local = localStorage.getItem(key);
        } catch {
          /* 무시 */
        }
        if (local !== null) pending.set(key, local);
      }
    }
    if (pending.size > 0) schedule();
  } catch {
    /* 서버가 응답하지 않으면 localStorage 만 사용 */
  } finally {
    clearTimeout(timeout);
  }
};

/** localStorage 에 쓰고, 동기화 대상 키면 서버에도 보낸다 (짧게 모아서). */
export const setStoredItem = (key: string, value: string) => {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* 저장 불가 환경에서는 메모리에서만 유지 */
  }
  if (enabled && isSynced(key)) {
    pending.set(key, value);
    schedule();
  }
};

const schedule = () => {
  if (timer) clearTimeout(timer);
  timer = setTimeout(() => {
    timer = null;
    void flushClientState();
  }, 200);
};

/**
 * 모아 둔 값을 서버로 보낸다. 순서가 뒤바뀌지 않도록 이전 전송이 끝난 뒤 보낸다.
 * keepalive: 페이지를 닫는 중에도 전송되도록 (브라우저 제한 64KB 를 넘으면 일반 전송)
 */
export const flushClientState = (keepalive = false): Promise<void> => {
  beforeFlush.forEach((fn) => {
    try {
      fn();
    } catch {
      /* 무시 */
    }
  });
  if (timer) {
    clearTimeout(timer);
    timer = null;
  }
  if (!enabled || pending.size === 0) return inflight;
  const body = JSON.stringify(Object.fromEntries(pending));
  pending.clear();
  const send = () =>
    fetch('/api/client-state', {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body,
      keepalive: keepalive && body.length < 60_000,
    }).then(
      () => undefined,
      () => undefined,
    );
  inflight = inflight.then(send);
  return inflight;
};

/** 저장 직전 작업 등록 (해제 함수 반환) */
export const onBeforeFlush = (fn: () => void) => {
  beforeFlush.add(fn);
  return () => {
    beforeFlush.delete(fn);
  };
};

// 데스크톱 앱이 창을 닫기 전에 호출한다 (끝나면 IPC 로 알림 → 앱 종료)
declare global {
  interface Window {
    __dbtoolFlush?: () => Promise<void>;
    ipc?: { postMessage: (msg: string) => void };
  }
}
window.__dbtoolFlush = () => flushClientState();
window.addEventListener('pagehide', () => void flushClientState(true));
