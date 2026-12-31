/**
 * 도중에 끊기면 안 되는 작업 가운데 탭의 실행 상태(runningTabs)에 없는 것: 커밋, 파일 내보내기, 데이터 소스 가져오기.
 * 데스크톱 앱을 닫기 전에 확인할 때 본다 (app/unfinished.ts).
 */
export type ActiveWork =
  | { kind: 'export' | 'import'; name: string }
  /** 응답을 기다리는 커밋. 일반 탭은 탭 ID, 멀티 탭은 대상별 세션 ID */
  | { kind: 'commit'; sessionId: string };

let current: readonly ActiveWork[] = [];
const listeners = new Set<() => void>();
const set = (next: readonly ActiveWork[]) => {
  current = next;
  listeners.forEach((f) => f());
};

/** 작업을 시작한다. 끝나면 돌려받은 함수를 부른다 */
export const startWork = (work: ActiveWork): (() => void) => {
  const entry = { ...work };
  set([...current, entry]);
  return () => set(current.filter((x) => x !== entry));
};

/** promise 가 끝날 때까지(성공이든 실패든) 진행 중인 작업으로 둔다 */
export const trackWork = <T>(work: ActiveWork, promise: Promise<T>): Promise<T> => promise.finally(startWork(work));

export const activeWork = () => current;
export const subscribeWork = (f: () => void) => {
  listeners.add(f);
  return () => {
    listeners.delete(f);
  };
};
