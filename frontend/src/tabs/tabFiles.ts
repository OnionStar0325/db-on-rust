import { LEGACY_TABS_KEY, TABS_KEY, addFlusher, clientStateEnabled, disableClientState, fitsKeepalive, reportSave, storedTabs } from '../utils/clientState';
import { tabLabel } from '../app/helpers';

/**
 * 에디터 탭 본문을 서버 데이터 폴더의 파일(tabs/<탭 ID>.sql)에 탭마다 따로 저장한다.
 * 바뀐 탭만 보내므로 큰 탭 하나가 다른 탭의 저장을 막거나 느리게 하지 않는다.
 * 서버의 파일 저장이 꺼져 있으면(웹 빌드 기본) 쓰지 않는다: 본문은 탭 목록과 함께 localStorage 에 둔다 (tabs.ts).
 */

/** 이 글자 수를 넘는 본문은 입력이 잠깐 멈출 때마다 보내지 않고 LARGE_SAVE_MS 에 한 번만 보낸다 */
export const LARGE_SQL = 1_000_000;
const SAVE_MS = 200;
const LARGE_SAVE_MS = 5_000;
const RETRY_MS = 10_000;

let ready = false;
/** 서버에 저장된 본문 (바뀌었는지 비교용. 탭 상태의 문자열과 같은 객체라 메모리를 더 쓰지 않는다) */
const saved = new Map<string, string>();
/** 보낼 본문 */
const queue = new Map<string, { name: string; sql: string }>();
/** 보내는 중인 본문 */
const sending = new Map<string, string>();
/** 서버가 거절한 본문 (너무 큼 등): 내용이 바뀔 때까지 다시 보내지 않는다 */
const rejected = new Map<string, string>();
/** 연결 실패 횟수: 한 번은 조용히 다시 보내고 이어서 실패하면 알린다 */
const networkFailures = new Map<string, number>();
let timer: ReturnType<typeof setTimeout> | null = null;
let slowTimer: ReturnType<typeof setTimeout> | null = null;
let inflight: Promise<void> = Promise.resolve();

export const usesTabFiles = () => ready;
export const savedTabBody = (id: string) => saved.get(id);

/** 시작 시 한 번 (hydrateClientState 뒤): 저장된 탭들의 본문을 읽는다. 읽지 못하면 빈 탭으로 덮어쓰지 않도록 저장을 끈다 */
export const hydrateTabBodies = async (retryDelays: number[] = [300, 1000]): Promise<void> => {
  if (!clientStateEnabled()) return;
  ready = true;
  const idsOf = (key: typeof TABS_KEY | typeof LEGACY_TABS_KEY) => {
    try {
      const v = JSON.parse(storedTabs(key) ?? '{}') as { tabs?: { id: string; file?: boolean; sql?: string }[] };
      return Array.isArray(v.tabs) ? v.tabs : [];
    } catch {
      return [];
    }
  };
  const ids = idsOf(TABS_KEY).filter((x) => x.file).map((x) => x.id);
  if (ids.length === 0) return;
  for (let attempt = 0; ; attempt++) {
    try {
      const res = await fetch('/api/tabs/read', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status} ${await res.text()}`);
      const bodies = (await res.json()) as Record<string, string>;
      for (const id of ids) if (typeof bodies[id] === 'string') saved.set(id, bodies[id]);
      // 이전 형식에서 옮기다가 끝난 탭: 파일이 없으면 이전 형식의 본문을 쓴다
      const missing = ids.filter((id) => !saved.has(id));
      if (missing.length > 0) {
        for (const x of idsOf(LEGACY_TABS_KEY)) if (missing.includes(x.id) && typeof x.sql === 'string') saved.set(x.id, x.sql);
      }
      return;
    } catch (err) {
      if (attempt < retryDelays.length) {
        await new Promise((r) => setTimeout(r, retryDelays[attempt]));
        continue;
      }
      ready = false;
      saved.clear();
      disableClientState();
      reportSave('tabs-load', { kind: 'load', detail: String(err) });
      return;
    }
  }
};

/** 바뀐 본문을 저장 대기에 넣는다. tabs 는 열려 있는 탭 전체 (목록에 없는 탭은 닫은 것으로 보고 잊는다) */
export const saveTabBodies = (tabs: { id: string; name: string; sql: string }[]) => {
  const open = new Set(tabs.map((x) => x.id));
  for (const m of [saved, queue, rejected, networkFailures]) for (const id of m.keys()) if (!open.has(id)) m.delete(id);

  for (const { id, name, sql } of tabs) {
    if (!sql) {
      // 빈 탭은 목록에 빈 본문으로 적는다 (파일 없음)
      queue.delete(id);
      saved.delete(id);
      continue;
    }
    // 보내는 중인 것이 끝나면 그 내용이 저장된 본문이 된다
    const latest = sending.get(id) ?? saved.get(id);
    if (latest === sql) {
      queue.delete(id);
      continue;
    }
    if (rejected.get(id) === sql) continue;
    queue.set(id, { name, sql });
  }
  schedule();
};

const isLarge = (id: string) => (queue.get(id)?.sql.length ?? 0) > LARGE_SQL;

const schedule = () => {
  const ids = [...queue.keys()];
  if (ids.some((id) => !isLarge(id) && !networkFailures.has(id))) {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void send((id) => !isLarge(id), false);
    }, SAVE_MS);
  }
  // 큰 본문과 다시 보내기: 이미 기다리고 있으면 그대로 둔다 (계속 입력해도 미뤄지지 않게)
  if (!slowTimer && ids.some((id) => isLarge(id) || networkFailures.has(id))) {
    const wait = ids.some((id) => isLarge(id) && !networkFailures.has(id)) ? LARGE_SAVE_MS : RETRY_MS;
    slowTimer = setTimeout(() => {
      slowTimer = null;
      void send(() => true, false);
    }, wait);
  }
};

/** 저장 대기 중인 본문을 차례로 보낸다 (이전 전송이 끝난 뒤, 보내는 순간의 최신 내용으로) */
const send = (pick: (id: string) => boolean, keepalive: boolean): Promise<void> => {
  const ids = [...queue.keys()].filter(pick);
  if (keepalive) {
    // 페이지를 닫는 중: 앞 전송을 기다리면 보낼 기회가 없다
    return Promise.all(ids.map((id) => sendOne(id, true))).then(() => undefined);
  }
  inflight = inflight.then(async () => {
    for (const id of ids) await sendOne(id, false);
  });
  return inflight;
};

const sendOne = async (id: string, keepalive: boolean) => {
  const item = queue.get(id);
  if (!item) return;
  const { name, sql } = item;
  queue.delete(id);
  sending.set(id, sql);
  const what = `tab:${id}`;
  try {
    const res = await fetch(`/api/tabs/${encodeURIComponent(id)}`, {
      method: 'PUT',
      headers: { 'Content-Type': 'text/plain;charset=UTF-8' },
      body: sql,
      keepalive: keepalive && fitsKeepalive(sql),
    });
    if (res.status >= 500) {
      // 디스크 가득 참 등: 바로 알리고 나중에 다시 보낸다
      networkFailures.set(id, 1);
      throw new Error(`HTTP ${res.status} ${await res.text()}`);
    }
    if (!res.ok) {
      rejected.set(id, sql);
      reportSave(what, { kind: 'save', detail: `${tabLabel(name)}: HTTP ${res.status} ${await res.text()}` });
      return;
    }
    saved.set(id, sql);
    rejected.delete(id);
    networkFailures.delete(id);
    reportSave(what, null);
  } catch (err) {
    if (!queue.has(id)) queue.set(id, item);
    const n = (networkFailures.get(id) ?? 0) + 1;
    networkFailures.set(id, n);
    if (n > 1) reportSave(what, { kind: 'save', detail: `${tabLabel(name)}: ${String(err)}` });
    schedule();
  } finally {
    if (sending.get(id) === sql) sending.delete(id);
  }
};

addFlusher((keepalive) => (ready ? send(() => true, keepalive) : Promise.resolve()));
