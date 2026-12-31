/**
 * 쿼리 실행 취소.
 *
 * 실행 요청마다 ID 를 붙여 두고(newRunId), 취소하면 서버에 그 ID 로 취소를 요청한다(/api/query/cancel).
 * 서버는 DB 에 실행 중인 문장을 멈추라고 요청하고, 원래 실행 요청에 취소 결과를 돌려준다.
 * 요청 연결을 바로 끊지 않는 이유: 끊으면 서버가 실행을 도중에 버려 연결 상태를 알 수 없게 된다.
 * 서버 응답이 오래 오지 않으면(서버는 최대 10초 기다림) 그때 요청을 끊는다.
 */
import { postJson } from './api';
import type { LostReason } from './cancelReport';

/** 서버가 취소를 기다리는 시간(10초)보다 넉넉히 기다린 뒤 요청을 끊는다 */
const ABORT_FALLBACK_MS = 15_000;

const runIds = new WeakMap<AbortController, Set<string>>();
const cancelled = new WeakSet<AbortController>();
/** 취소 요청을 서버에 전하지 못한 실행 */
const requestFailed = new WeakSet<AbortController>();
/** 지금 실행 중인 문장이 취소할 수 없는 문장(Oracle DDL, PL/SQL)인 실행 */
const held = new WeakSet<AbortController>();
/** 지금 문장까지만 실행하고 남은 문장은 실행하지 않을 실행 */
const stopping = new WeakSet<AbortController>();

/** 문장을 실행하기 직전에 부른다. on 이면 다음에 풀 때까지 이 실행의 취소 요청(버튼, 단축키, 탭 전환 등)을 모두 무시한다 */
export const holdCancel = (controller: AbortController, on: boolean): void => {
  if (on) held.add(controller);
  else held.delete(controller);
};

/** 지금 이 실행을 취소할 수 없는지 */
export const isCancelHeld = (controller: AbortController | null | undefined): boolean => !!controller && held.has(controller);

/** 취소할 수 없는 문장이 끝나면 멈춘다: 그 문장은 끝까지 실행하고, 스크립트의 남은 문장은 실행하지 않는다 */
export const stopAfterStatement = (controller: AbortController | null | undefined): void => {
  if (controller) stopping.add(controller);
};
export const isStopping = (controller: AbortController): boolean => stopping.has(controller);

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
  if (!controller || cancelled.has(controller) || held.has(controller)) return;
  cancelled.add(controller);
  const ids = runIds.get(controller);
  if (!ids || ids.size === 0) {
    controller.abort();
    return;
  }
  for (const id of ids) {
    postJson('/api/query/cancel', { run_id: id }).then(
      (res) => {
        if (!res.ok) requestFailed.add(controller);
      },
      () => {
        requestFailed.add(controller);
        controller.abort();
      },
    );
  }
  setTimeout(() => controller.abort(), ABORT_FALLBACK_MS);
};

/** 취소한 실행의 응답을 받지 못했을 때 그 이유 */
export const lostReasonOf = (controller: AbortController): LostReason => (requestFailed.has(controller) ? 'requestFailed' : 'noAnswer');

/** 사용자가 취소한 실행인지 (취소된 실행의 결과는 보여 주지 않는다. 알릴 것은 cancelledNotice 가 정한다) */
export const wasCancelled = (controller: AbortController): boolean => cancelled.has(controller);

/** 서버가 취소한 실행에 돌려준 결과 (실행 응답의 대상 하나) */
export interface CancelledRun {
  success?: boolean;
  data?: { columns: unknown[]; affected_rows: number } | null;
  error?: string | null;
  tx_reset?: boolean;
}

/**
 * 취소한 실행에서 대화 상자로도 알려야 할 것. 보통은 없다. "취소됨"과 사실이 다를 때만 알린다.
 * (어떻게 끝났는지는 늘 결과 영역과 Console Output 에 표시한다: cancelReport.ts)
 * - finished: 취소가 닿기 전에 끝나 데이터에 반영됐다 (수동 커밋이면 트랜잭션에 남았다)
 * - sessionLost: 수동 커밋 세션이 닫혀 그 전의 커밋하지 않은 변경도 롤백됐다
 * - note: 서버가 덧붙인 설명 (서버에서 아직 끝나지 않은 문장 등)
 */
export const cancelledNotice = (
  o: CancelledRun | undefined,
  hadPending: boolean,
): { kind: 'finished'; affected: number } | { kind: 'sessionLost' } | { kind: 'note'; text: string } | null => {
  if (!o) return null;
  if (o.success) return o.data && o.data.columns.length === 0 ? { kind: 'finished', affected: o.data.affected_rows } : null;
  if (o.tx_reset) return hadPending ? { kind: 'sessionLost' } : null;
  return o.error && o.error !== 'Cancelled by user' ? { kind: 'note', text: o.error } : null;
};

/** 취소된 실행이면 AbortError 를 던져 실행 흐름을 조용히 끝낸다 */
export const throwIfCancelled = (controller: AbortController): void => {
  if (cancelled.has(controller)) throw new DOMException('cancelled by user', 'AbortError');
};
