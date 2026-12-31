import type { TFunction } from '../i18n';
import type { CancelledRun } from './runCancel';
import { localizeServerNote } from './serverNotes';

/**
 * 취소를 누른 실행이 실제로 어떻게 끝났는지. 결과 영역과 Console Output 에 표시한다.
 * - cancelled: DB 가 문장을 멈췄다
 * - stopping: 취소를 요청했지만 문장이 DB 에서 아직 멈추지 않았다
 * - finished: 취소가 닿기 전에 끝났다
 * - failed: 취소가 닿기 전에 오류로 끝났다
 * - unknown: 결과를 확인하지 못했다 (취소 요청 실패, 응답 없음, 커밋 확인 실패)
 * - notRun: 실행하기 전에 멈췄다
 */
export type CancelState = 'cancelled' | 'stopping' | 'finished' | 'failed' | 'unknown' | 'notRun';

/** 응답을 받지 못한 이유: 취소 요청을 보내지 못했다 / 요청했지만 답이 오지 않았다 */
export type LostReason = 'requestFailed' | 'noAnswer';

export interface CancelItem {
  state: CancelState;
  /** finished 인 변경 문장의 영향받은 행 수. 조회문이면 없다 */
  affected?: number;
  /** 서버가 알려 준 문장 (오류 원문, 덧붙인 설명) */
  detail?: string;
  lost?: LostReason;
}

/** 화면에 보여 줄 내용. 말은 실행한 때의 화면 언어로 만든다 (runError 와 같다) */
export interface CancelReport {
  title: string;
  lines: string[];
  /** "취소됨"이 아닌 것이 있다: 확인이 필요하다 */
  warn: boolean;
}

/** 스크립트에서 취소한 때의 문장 수. at: 실행하던 문장 번호(1부터), 문장 사이에서 멈췄으면 null */
export interface ScriptCount {
  total: number;
  at: number | null;
  done: number;
  failed: number;
}

const CANCELLED = 'Cancelled by user';

/** 실행 응답의 대상 하나를 읽는다. 응답이 없으면 unknown */
export const cancelItemOf = (o: CancelledRun | null | undefined, lost: LostReason = 'noAnswer'): CancelItem => {
  if (!o) return { state: 'unknown', lost };
  if (o.success) return { state: 'finished', affected: o.data && o.data.columns.length === 0 ? o.data.affected_rows : undefined };
  const error = o.error ?? '';
  if (error.startsWith('The commit could not be confirmed: ')) return { state: 'unknown', detail: error };
  if (error !== CANCELLED && !error.startsWith(`${CANCELLED}. `)) return { state: 'failed', detail: error };
  const note = error.slice(CANCELLED.length + 2);
  if (note.startsWith('The server has not stopped the cancelled statement yet')) return { state: 'stopping', detail: error };
  // 세션을 닫았다는 설명은 잃은 변경이 있을 때만 따로 알린다 (cancelledNotice 의 sessionLost)
  return { state: 'cancelled', detail: note && !o.tx_reset ? error : undefined };
};

/** 대상 하나가 어떻게 끝났는지 한 줄로 */
const lineOf = (item: CancelItem, manual: boolean, t: TFunction): string => {
  const detail = item.detail ? localizeServerNote(item.detail, t) : '';
  switch (item.state) {
    case 'cancelled':
      return detail || t('run.cancel.cancelled');
    case 'stopping':
      return detail;
    case 'finished':
      return item.affected === undefined
        ? t('run.cancel.queryFinished')
        : t(manual ? 'run.finishedBeforeCancelTx' : 'run.finishedBeforeCancel', { n: item.affected });
    case 'failed':
      return t('run.cancel.failed', { error: detail || t('ds.errUnknown') });
    case 'unknown':
      return detail || t(item.lost === 'requestFailed' ? 'run.cancel.requestFailed' : 'run.cancel.noAnswer');
    case 'notRun':
      return t('run.cancel.notRun');
  }
};

const countLine = (c: ScriptCount, t: TFunction): string => {
  const left = c.total - c.done - c.failed - (c.at === null ? 0 : 1);
  return t(c.at === null ? 'run.cancel.scriptBetween' : 'run.cancel.scriptAt', { total: c.total, at: c.at ?? 0, done: c.done, failed: c.failed, left });
};

const TITLE = {
  cancelled: 'run.cancelledTitle',
  stopping: 'run.cancel.stoppingTitle',
  finished: 'run.cancel.finishedTitle',
  failed: 'run.cancel.failedTitle',
  unknown: 'run.cancel.unknownTitle',
  notRun: 'run.cancelledTitle',
} as const;

const isCancelled = (item: CancelItem) => item.state === 'cancelled' || item.state === 'notRun';

/** 한 접속에서 실행한 문장이나 스크립트 */
export const cancelReport = (item: CancelItem, script: ScriptCount | null, manual: boolean, t: TFunction): CancelReport => ({
  title: t(TITLE[item.state]),
  lines: [
    // 제목이 이미 말한 것은 되풀이하지 않는다
    ...(isCancelled(item) && !item.detail
      ? []
      : item.state === 'finished' && item.affected === undefined
        ? [t('run.cancel.resultNotShown')]
        : item.state === 'failed'
          ? [localizeServerNote(item.detail ?? '', t) || t('ds.errUnknown')]
          : [lineOf(item, manual, t)]),
    ...(script ? [countLine(script, t)] : []),
  ],
  warn: !isCancelled(item) || !!item.detail,
});

export interface CancelTarget {
  name: string;
  item: CancelItem;
  script: ScriptCount | null;
}

/** 여러 DB 에 함께 실행한 문장: DB 마다 어떻게 끝났는지 적는다 */
export const multiCancelReport = (targets: CancelTarget[], manual: boolean, t: TFunction): CancelReport => {
  const n = targets.filter((x) => isCancelled(x.item)).length;
  const total = targets.length;
  return {
    title: n === total ? t('run.cancel.allTitle', { total }) : n > 0 ? t('run.cancel.someTitle', { n, total }) : t('run.cancel.noneTitle'),
    lines: targets.map((x) => `${x.name}: ${lineOf(x.item, manual, t)}${x.script ? ` ${countLine(x.script, t)}` : ''}`),
    warn: n < total || targets.some((x) => !!x.item.detail),
  };
};

/** Console Output 에 적는 한 덩어리 */
export const cancelReportText = (r: CancelReport): string => [r.title, ...r.lines].join('\n');
