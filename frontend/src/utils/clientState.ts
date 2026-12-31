/**
 * 화면 상태(에디터 탭, 설정, 언어)를 서버 데이터 폴더에도 보관한다.
 *
 * 데스크톱 앱은 실행할 때마다 내장 서버 포트(= 페이지 origin)가 바뀌어 localStorage 가 비어 버린다.
 * 그래서 시작할 때 서버 파일(client-state.json)의 값을 localStorage 로 먼저 채우고(hydrate),
 * 이후 이 키들에 쓰는 값은 서버에도 보낸다. 기존 코드는 그대로 localStorage 에서 읽는다.
 * 서버의 파일 저장이 꺼져 있으면(웹 빌드 기본) 아무 것도 하지 않고 localStorage 만 쓴다.
 *
 * 에디터 탭은 파일 저장이 켜져 있으면 목록만 TABS_KEY 에 두고 본문은 탭마다 파일로 저장한다 (tabs/tabFiles.ts).
 * LEGACY_TABS_KEY 는 본문까지 한 값에 넣던 형식이다. localStorage 만 쓸 때의 저장 형식이고, 서버에 남은 값은
 * 새 형식으로 옮기기 전의 백업으로 두고 덮어쓰지 않는다.
 */

/** 서버에도 보관하는 키 */
export const TABS_KEY = 'dbms.tabs.v2';
export const LEGACY_TABS_KEY = 'dbms.tabs.v1';
export const SYNCED_KEYS = [TABS_KEY, LEGACY_TABS_KEY, 'dbms.settings.v1', 'dbms.lang'] as const;

let enabled = false;
/** 서버에서 읽은 탭 값. localStorage 한도(약 5MB)를 넘어도 복원할 수 있게 메모리에 둔다 */
const fromServer = new Map<string, string>();
const pending = new Map<string, string | null>();
let timer: ReturnType<typeof setTimeout> | null = null;
let inflight: Promise<void> = Promise.resolve();
/** 저장 직전에 실행할 작업 (예: 디바운스 중인 탭 저장을 즉시 반영) */
const beforeFlush = new Set<() => void>();
/** 여기 말고 따로 저장하는 값의 전송 (탭 본문) */
const flushers = new Set<(keepalive: boolean) => Promise<void>>();

/** 서버 파일 저장을 쓰는지 (hydrateClientState 뒤에 정해진다) */
export const clientStateEnabled = () => enabled;

/** 서버의 저장값을 읽지 못했을 때: 덮어쓰지 않도록 이번 실행에서는 서버에 저장하지 않는다 */
export const disableClientState = () => {
  enabled = false;
  pending.clear();
};

/** 저장된 탭 값: 서버에서 읽은 값, 없으면 localStorage */
export const storedTabs = (key: typeof TABS_KEY | typeof LEGACY_TABS_KEY): string | null =>
  fromServer.get(key) ?? localStorage.getItem(key);

// ---- 저장 실패 알림. 같은 대상(what)은 다시 성공할 때까지 한 번만 알린다
export interface SaveProblem {
  kind: 'save' | 'load';
  detail: string;
}
const failing = new Set<string>();
const unreported: SaveProblem[] = [];
let problemListener: ((p: SaveProblem) => void) | null = null;

/** 저장 결과를 알린다 (problem = null 이면 성공) */
export const reportSave = (what: string, problem: SaveProblem | null) => {
  if (!problem) {
    failing.delete(what);
    return;
  }
  if (failing.has(what)) return;
  failing.add(what);
  if (problemListener) problemListener(problem);
  else unreported.push(problem);
};

/** 저장하지 못하고 있는 내용이 있는지 */
export const hasSaveProblem = () => failing.size > 0;

/** 저장 실패를 받는다. 화면이 뜨기 전에 생긴 것도 이때 전달한다 (해제 함수 반환) */
export const onSaveProblem = (fn: (p: SaveProblem) => void) => {
  problemListener = fn;
  unreported.splice(0).forEach(fn);
  return () => {
    if (problemListener === fn) problemListener = null;
  };
};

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
      if (key === TABS_KEY || key === LEGACY_TABS_KEY) {
        if (typeof server === 'string') fromServer.set(key, server);
        // 본문이 서버 파일에 있으므로 서버에 없는 목록은 쓸 수 없고, 새 목록이 있으면 이전 형식은 보지 않는다
        if ((key === TABS_KEY && typeof server !== 'string') || (key === LEGACY_TABS_KEY && fromServer.has(TABS_KEY))) {
          try {
            localStorage.removeItem(key);
          } catch {
            /* 저장 불가 환경 */
          }
          continue;
        }
      }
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

/** localStorage 에 쓰고, 동기화 대상 키면 서버에도 보낸다 (짧게 모아서). 어디에도 저장하지 못하면 false */
export const setStoredItem = (key: string, value: string): boolean => {
  let ok = true;
  try {
    localStorage.setItem(key, value);
  } catch {
    // 저장 불가 환경이나 한도 초과: 메모리에서만 유지
    ok = false;
  }
  if (enabled && isSynced(key)) {
    pending.set(key, value);
    schedule();
    return true;
  }
  return ok;
};

const schedule = () => {
  if (timer) clearTimeout(timer);
  timer = setTimeout(() => {
    timer = null;
    void sendPending(false);
  }, 200);
};

/** keepalive 요청으로 보낼 수 있는 크기인지 (브라우저 제한 64KB. 글자 수가 아니라 UTF-8 바이트 기준) */
export const fitsKeepalive = (body: string) => body.length < 60_000 && new TextEncoder().encode(body).length < 60_000;

/**
 * 마지막 입력까지 저장하고 기다린다 (창을 닫을 때).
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
  const others = [...flushers].map((fn) => fn(keepalive));
  return Promise.all([sendPending(keepalive), ...others]).then(() => undefined);
};

/** 모아 둔 값을 서버로 보낸다. 순서가 뒤바뀌지 않도록 이전 전송이 끝난 뒤 보낸다 */
const sendPending = (keepalive: boolean): Promise<void> => {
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
      keepalive: keepalive && fitsKeepalive(body),
    }).then(
      async (res) => reportSave('client-state', res.ok ? null : { kind: 'save', detail: `HTTP ${res.status} ${await res.text()}` }),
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

/** 따로 저장하는 값의 전송 등록 */
export const addFlusher = (fn: (keepalive: boolean) => Promise<void>) => {
  flushers.add(fn);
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
