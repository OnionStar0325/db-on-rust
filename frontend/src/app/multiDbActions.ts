import { multiSessionId } from '../tabs/tabs';
import { localizeServerNote } from '../utils/serverNotes';
import { cancelItemOf, cancelReportText, multiCancelReport } from '../utils/cancelReport';
import type { CancelTarget } from '../utils/cancelReport';
import { cancelledNotice, isStopping, lostReasonOf, newRunId, throwIfCancelled, wasCancelled } from '../utils/runCancel';
import type { ConnectionProfile, MultiDbResult, QueryResult } from '../types';
import { dbTimeOf } from '../types';
import { postJson } from '../utils/api';
import { dbKindFromUrl } from '../utils/dbKind';
import { parseResultResponse } from '../utils/losslessJson';
import { classifyWrites, isUnboundedWrite, runsToCompletion, splitOptionsFor, splitStatements, statementAtOffset } from '../utils/sqlStatements';
import { preview, txModeOf, envBadgeOf } from './helpers';
import type { RunMode } from './helpers';
import type { AppState } from './state';
import type { TxActions } from './txActions';

// ---- 멀티 DB 탭: 대상 DB 들에 같은 SQL 을 병렬로 실행한다 (자동 커밋, 커넥션 풀 사용)
export function createMultiDbActions(s: AppState & Pick<TxActions, 'setMultiPending' | 'txRequest'>) {
  const {
    t, message, settings, tabs, setTabs, activeTabId, activeTabIdRef, isRunning, startRun, endRun, holdRun, selectionRef, sqlRef,
    multiTargetsOf, setTargetPickerOpen, setMultiRun, setCacheVersion, log, setMultiPending, txRequest,
  } = s;

  const handleRunMultiDb = async (mode: RunMode) => {
    if (isRunning) return;
    const tab = tabs.find((x) => x.id === activeTabId);
    if (mode === 'explain') {
      message.warning(t('multi.explainUnsupported'));
      return;
    }
    const targets = multiTargetsOf(tab);
    if (targets.length === 0) {
      message.warning(t('multi.noTargets'));
      setTargetPickerOpen(true);
      return;
    }
    const { selectedText } = selectionRef.current;
    const text = selectedText.trim()
      ? selectedText
      : mode === 'script'
        ? sqlRef.current
        : statementAtOffset(sqlRef.current, selectionRef.current.offset, splitOptionsFor(dbKindFromUrl(targets[0].connection_url)))?.text ?? '';
    if (!text.trim()) {
      message.warning(t('app.nothingToRun'));
      return;
    }

    // 대상별 실행 문장 (스크립트는 대상 DB 의 문법으로 나눈다)
    const plans = targets.map((c) => ({
      c,
      statements: mode === 'script' ? splitStatements(text, splitOptionsFor(dbKindFromUrl(c.connection_url))).map((s) => s.text) : [text],
    }));

    // 위험 쿼리 확인: WHERE 없는 UPDATE/DELETE, 확인이 필요한 환경(운영 등)의 DML
    const allStatements = [...new Set(plans.flatMap((p) => p.statements))];
    if (settings.exec.warnNoWhere) {
      for (const st of allStatements) {
        if (isUnboundedWrite(st) && !(await message.confirm({ message: t('app.confirmNoWhere', { sql: preview(st) }), envs: targets.map(envBadgeOf), danger: true }))) return;
      }
    }
    if (settings.exec.confirmDml) {
      // 조회가 아닌 문장 판정은 서버의 읽기 전용 기준과 같다 (대상 DB 문법으로)
      const writesOf = await Promise.all(
        plans.map((p) => (p.c.environment.require_confirmation_for_dml ? classifyWrites(dbKindFromUrl(p.c.connection_url), p.statements) : Promise.resolve([]))),
      );
      const guarded = plans
        .map((p, k) => ({ ...p, writes: writesOf[k] }))
        .filter((p) => p.c.environment.require_confirmation_for_dml && p.writes.some(Boolean));
      if (guarded.length > 0) {
        const env = guarded
          .map((p) => `${p.c.name} (${typeof p.c.environment.level === 'string' ? p.c.environment.level : p.c.environment.level.custom})`)
          .join(', ');
        const st = guarded[0].statements.find((_s, i) => guarded[0].writes[i]) ?? text;
        if (!(await message.confirm({ message: t('app.confirmDml', { env, sql: preview(st) }), envs: guarded.map((p) => envBadgeOf(p.c)), danger: true }))) return;
      }
    }

    // 수동 커밋: 대상마다 전용 세션에서 실행한다 (서버 세션은 접속 하나에만 묶이므로 대상별로 따로 요청)
    const manual = !!tab && txModeOf(tab, null) === 'manual';
    const tabId = activeTabId;

    const controller = new AbortController();
    startRun(tabId, controller);
    setTabs((prev) => prev.map((x) => (x.id === tabId && x.cancelReport ? { ...x, cancelReport: null } : x)));
    type Outcome = {
      target_id: string;
      success: boolean;
      data?: QueryResult | null;
      error?: string | null;
      executed_sql?: string;
      tx_pending?: boolean | null;
      has_more?: boolean;
    };
    // 큰 숫자를 반올림하지 않고 읽는다 (차이 보기에서 다른 값이 같아 보이지 않도록)
    const outcomesOf = async <T extends Outcome>(res: Response): Promise<T[]> => parseResultResponse<{ outcomes?: T[] }>(await res.text()).outcomes ?? [];
    // 요청마다 실행 ID 를 붙인다 (취소하면 서버가 DB 쪽에서 문장을 멈춘다)
    const post = async (body: Record<string, unknown>) => {
      const timeout_secs = settings.exec.queryTimeoutSec > 0 ? settings.exec.queryTimeoutSec : undefined;
      return postJson('/api/query/execute', { ...body, run_id: newRunId(controller), timeout_secs, history: true }, controller.signal);
    };
    // 대상별 문장 진행. round 는 지금 실행하는 차례이고 answers 는 이 차례에 받은 응답이다
    const doneOf = new Map<string, number>();
    const failedOf = new Map<string, number>();
    const stopped = new Set<string>();
    let round = 0;
    let reported = false;
    let answers = new Map<string, Outcome>();
    /** 취소한 실행이 대상마다 실제로 어떻게 끝났는지 결과 영역과 Console Output 에 남긴다. sent 는 이 차례의 문장을 보냈는지 */
    const reportCancel = (sent: boolean) => {
      reported = true;
      const items = plans.map((p): CancelTarget & { sql: string } => {
        const total = p.statements.length;
        const [done, failed] = [doneOf.get(p.c.id) ?? 0, failedOf.get(p.c.id) ?? 0];
        const over = round >= total || stopped.has(p.c.id);
        const item: CancelTarget['item'] = !over
          ? sent
            ? cancelItemOf(answers.get(p.c.id), lostReasonOf(controller))
            : { state: 'notRun' }
          : stopped.has(p.c.id)
            ? { state: 'failed', detail: final.get(p.c.id)?.error ?? undefined }
            : { state: 'finished' };
        const at = !over && sent ? round + 1 : null;
        return { name: p.c.name, item, script: total > 1 ? { total, at, done, failed } : null, sql: `-- [${p.c.name}]\n${p.statements[Math.min(round, total - 1)] ?? ''}` };
      });
      const report = multiCancelReport(items, manual, t);
      setTabs((prev) => prev.map((x) => (x.id === tabId ? { ...x, cancelReport: report } : x)));
      log({ kind: 'cancel', sql: [...new Set(items.map((x) => x.sql))].join('\n'), error: cancelReportText(report), warn: report.warn });
    };
    /** 취소된 실행은 결과를 보여 주지 않고 끝낸다. "취소됨"과 사실이 다른 대상은 대화 상자로도 알린다 */
    const endIfCancelled = (outcomes: Map<string, Outcome & { tx_reset?: boolean }>) => {
      if (!wasCancelled(controller)) return;
      reportCancel(true);
      const lines = targets.flatMap((c) => {
        const notice = cancelledNotice(outcomes.get(c.id), !!tab?.multiTxPending[c.id]);
        if (!notice) return [];
        if (notice.kind === 'sessionLost') return [t('tx.sessionResetTarget', { name: c.name })];
        const text = notice.kind === 'note' ? localizeServerNote(notice.text, t) : t(manual ? 'run.finishedBeforeCancelTx' : 'run.finishedBeforeCancel', { n: notice.affected });
        return [`${c.name}: ${text}`];
      });
      if (lines.length > 0) message.warning(lines.join('\n'));
      throwIfCancelled(controller);
    };
    const targetDto = (c: ConnectionProfile, sql: string) => ({
      id: c.id,
      kind: dbKindFromUrl(c.connection_url),
      connection_url: c.connection_url,
      sql,
    });
    /** 한 차례 실행: 대상 ID 별 응답 (HTTP 오류면 error 만 채운다) */
    const runBatch = async (batch: { c: ConnectionProfile; sql: string }[]): Promise<Map<string, Outcome>> => {
      const out = new Map<string, Outcome>();
      answers = new Map();
      const fail = (id: string, error: string): Outcome => ({ target_id: id, success: false, error });
      if (manual) {
        await Promise.all(
          batch.map(async ({ c, sql }) => {
            const res = await post({ targets: [targetDto(c, sql)], tx_session: multiSessionId(tabId, c.id) });
            const o = res.ok ? (await outcomesOf<Outcome & { tx_reset?: boolean }>(res))[0] : undefined;
            // 수동 커밋 세션의 연결 상태를 알 수 없어 서버가 세션을 닫았다 (커밋하지 않은 변경은 롤백됨)
            if (o?.tx_reset && !wasCancelled(controller)) message.warning(t('tx.sessionResetTarget', { name: c.name }));
            if (o) answers.set(c.id, o);
            out.set(c.id, o ? { ...o, target_id: c.id } : fail(c.id, res.ok ? t('ds.errUnknown') : `HTTP ${res.status}`));
          }),
        );
        const pending = Object.fromEntries(
          [...out.values()].filter((o) => typeof o.tx_pending === 'boolean').map((o) => [o.target_id, !!o.tx_pending]),
        );
        if (Object.keys(pending).length > 0) setMultiPending(tabId, pending);
        endIfCancelled(out);
        return out;
      }
      const res = await post({ targets: batch.map(({ c, sql }) => targetDto(c, sql)) });
      const outcomes: Outcome[] = res.ok ? await outcomesOf(res) : [];
      answers = new Map(outcomes.map((o) => [o.target_id, o]));
      for (const { c } of batch) {
        out.set(c.id, outcomes.find((x) => x.target_id === c.id) ?? fail(c.id, res.ok ? t('ds.errUnknown') : `HTTP ${res.status}`));
      }
      endIfCancelled(out);
      return out;
    };
    // 대상별 마지막 결과 (실행하지 못한 대상은 실패)
    const final = new Map<string, { data: QueryResult | null; error: string | null; sql: string; truncated: boolean }>();
    const ddlDone = new Set<string>();
    try {
      const rounds = Math.max(...plans.map((p) => p.statements.length));
      for (let i = 0; i < rounds; i++) {
        round = i;
        const batch = plans.filter((p) => i < p.statements.length && !stopped.has(p.c.id));
        if (batch.length === 0 || isStopping(controller)) break;
        // 앞 차례의 응답을 읽는 동안 취소했으면 다음 문장을 보내지 않는다
        if (wasCancelled(controller)) reportCancel(false);
        throwIfCancelled(controller);
        // 대상들을 한 요청으로 실행하므로 어느 대상이 먼저 끝났는지 모른다: 이 차례가 모두 끝날 때까지 취소를 막는다
        holdRun(tabId, controller, batch.some((p) => runsToCompletion(dbKindFromUrl(p.c.connection_url), p.statements[i])));
        const outcomes = await runBatch(batch.map((p) => ({ c: p.c, sql: p.statements[i] })));
        for (const p of batch) {
          const o = outcomes.get(p.c.id);
          const ok = !!o?.success && !!o.data;
          const executed = `-- [${p.c.name}]\n${o?.executed_sql ?? p.statements[i]}`;
          (ok ? doneOf : failedOf).set(p.c.id, ((ok ? doneOf : failedOf).get(p.c.id) ?? 0) + 1);
          if (ok) {
            final.set(p.c.id, { data: o!.data!, error: null, sql: p.statements[i], truncated: !!o!.has_more });
            log({ kind: 'query', sql: executed, ms: dbTimeOf(o!.data!), rows: o!.data!.total_rows, affected: o!.data!.affected_rows });
            if (/^\s*(create|alter|drop|truncate|rename|comment)\b/i.test(p.statements[i])) ddlDone.add(p.c.id);
          } else {
            const error = o?.error ? localizeServerNote(o.error, t) : t('ds.errUnknown');
            final.set(p.c.id, { data: null, error, sql: p.statements[i], truncated: false });
            log({ kind: 'error', sql: executed, error });
            if (mode !== 'script' || settings.exec.scriptStopOnError) stopped.add(p.c.id);
          }
        }
      }

      // 대상 순서대로 (결과가 없는 대상은 실패로 표시)
      const results: MultiDbResult[] = targets.map((c) => {
        const r = final.get(c.id);
        return {
          connectionId: c.id,
          connectionName: c.name,
          color: c.environment.primary_color,
          success: !!r?.data,
          data: r?.data ?? null,
          error: r?.data ? null : r?.error ? localizeServerNote(r.error, t) : t('ds.errUnknown'),
          sql: r?.sql,
          truncated: r?.truncated ?? false,
        };
      });
      const run = { sql: text, time: new Date().toLocaleTimeString(), results };
      // 다른 창/탭을 보는 중이면 결과를 탭에 넣어 두고, 다시 열 때 보여 준다
      if (activeTabIdRef.current === tabId) setMultiRun(run);
      else setTabs((list) => list.map((x) => (x.id === tabId ? { ...x, multiRun: run, freshResult: true } : x)));

      // DDL 이면 성공한 대상의 캐시를 갱신 (공용 캐시를 쓰는 대상은 그 공용 영역이 갱신된다)
      if (ddlDone.size > 0) {
        Promise.all(
          targets
            .filter((c) => ddlDone.has(c.id))
            .map((c) =>
              postJson('/api/cache/refresh', { kind: dbKindFromUrl(c.connection_url), connection_url: c.connection_url, connection_id: c.id }).catch(() => undefined),
            ),
        ).then(() => setCacheVersion((v) => v + 1));
      }
    } catch (err) {
      // 취소했지만 실행 응답을 받지 못해 요청을 끊었다: 응답이 없는 대상은 취소됐는지 알 수 없다
      if (controller.signal.aborted && !reported) reportCancel(true);
      else if ((err as { name?: string })?.name !== 'AbortError') message.error(t('app.queryFailedTitle'), String(err));
    } finally {
      endRun(tabId);
    }
  };

  // 멀티 DB 탭의 대상 변경. 커밋하지 않은 변경이 있으면 막는다 (먼저 커밋/롤백)
  const editMultiTargets = () => {
    if (tabs.find((x) => x.id === activeTabId)?.txPending) {
      message.warning(t('multi.pendingBlocksTargets'));
      return;
    }
    setTargetPickerOpen(true);
  };
  const setMultiTargets = (ids: string[]) => {
    const tab = tabs.find((x) => x.id === activeTabId);
    if (!tab) return;
    if (tab.txPending) {
      message.warning(t('multi.pendingBlocksTargets'));
      return;
    }
    // 빠진 대상의 수동 커밋 세션은 닫는다 (대기 변경이 없으므로 잃는 것이 없다)
    for (const c of tab.multiTargets.filter((c) => !ids.includes(c))) void txRequest('close', { session_id: multiSessionId(tab.id, c) });
    setTabs((prev) => prev.map((x) => (x.id === tab.id ? { ...x, multiTargets: ids, multiTxPending: {} } : x)));
  };

  return { handleRunMultiDb, editMultiTargets, setMultiTargets };
}

export type MultiDbActions = ReturnType<typeof createMultiDbActions>;
