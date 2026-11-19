/**
 * 쿼리 실행 취소.
 *
 * 실행 요청마다 ID 를 붙여 두고(newRunId), 취소하면 서버에 그 ID 로 취소를 요청한다(/api/query/cancel).
 * 서버는 DB 에 실행 중인 문장을 멈추라고 요청하고, 원래 실행 요청에 취소 결과를 돌려준다.
 * 요청 연결을 바로 끊지 않는 이유: 끊으면 서버가 실행을 도중에 버려 연결 상태를 알 수 없게 된다.
 * 서버 응답이 오래 오지 않으면(서버는 최대 10초 기다림) 그때 요청을 끊는다.
 */
import { postJson } from './api';

/** 서버가 취소를 기다리는 시간(10초)보다 넉넉히 기다린 뒤 요청을 끊는다 */
const ABORT_FALLBACK_MS = 15_000;

const runIds = new WeakMap<AbortController, Set<string>>();
const cancelled = new WeakSet<AbortController>();

/** 이 실행(컨트롤러)에 속한 요청 하나의 ID 를 만든다. 실행 요청 본문의 run_id 로 보낸다 */
export const newRunId = (controller: AbortController): string => {
  const id = `run-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  const set = runIds.get(controller) ?? new Set<string>();
  set.add(id);
  runIds.set(controller, set);
  return id;
};

/** 실행 취소: 서버에 DB 쪽 취소를 요청하고, 응답이 늦으면 요청을 끊는다 */
export const cancelRun = (controller: AbortController | null | undefined): void => {
  if (!controller || cancelled.has(controller)) return;
  cancelled.add(controller);
  const ids = runIds.get(controller);
  if (!ids || ids.size === 0) {
    controller.abort();
    return;
  }
  for (const id of ids) postJson('/api/query/cancel', { run_id: id }).catch(() => controller.abort());
  setTimeout(() => controller.abort(), ABORT_FALLBACK_MS);
};

/** 사용자가 취소한 실행인지 (취소된 실행의 결과·오류는 보여 주지 않는다: 이전처럼 조용히 끝낸다) */
export const wasCancelled = (controller: AbortController): boolean => cancelled.has(controller);

/** 취소된 실행이면 AbortError 를 던져 실행 흐름을 조용히 끝낸다 */
export const throwIfCancelled = (controller: AbortController): void => {
  if (cancelled.has(controller)) throw new DOMException('cancelled by user', 'AbortError');
};
