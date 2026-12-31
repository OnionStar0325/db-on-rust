import type { RunError, RunMark, TabState } from '../tabs/tabs';
import { dropStoredCursors, markSessionCursor, openNewSlot } from '../tabs/resultSlots';
import { localizeServerNote } from '../utils/serverNotes';
import { cancelItemOf, cancelReport, cancelReportText } from '../utils/cancelReport';
import type { CancelItem } from '../utils/cancelReport';
import { cancelRun, cancelledNotice, isStopping, lostReasonOf, newRunId, throwIfCancelled, wasCancelled } from '../utils/runCancel';
import type { DatabaseKind, GridContext, PoolStatus, QueryResult } from '../types';
import { dbTimeOf } from '../types';
import { postJson } from '../utils/api';
import { dbKindFromUrl } from '../utils/dbKind';
import { parseResultResponse } from '../utils/losslessJson';
import { fitSelection } from '../utils/formatSelection';
import { formatKindsOf } from '../utils/formatKinds';
import { classifyWrites, isUnboundedWrite, runsToCompletion, splitOptionsFor, splitStatements, statementAtOffset } from '../utils/sqlStatements';
import type { CursorActions } from './cursorActions';
import { envBadgeOf, explainPlan, preview, txModeOf } from './helpers';
import type { RunMode } from './helpers';
import type { MultiDbActions } from './multiDbActions';
import type { AppState } from './state';
import type { TxActions } from './txActions';

/** 실행 응답의 대상별 결과. 큰 숫자를 반올림하지 않고 읽는다 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const outcomesOf = async (res: Response): Promise<any[]> => parseResultResponse<{ outcomes?: any[] }>(await res.text()).outcomes ?? [];

/** 에디터의 SQL 을 다루는 동작: 포맷, 변수 추출, 실행(문장/스크립트/Explain), 취소 */
/** 결과 그리드별(탭 ID:결과 ID) 마지막 그리드 문맥(PK) 요청 번호 */
const gridContextSeq = new Map<string, number>();

export function createQueryActions(
  s: AppState & Pick<CursorActions, 'closeCursor'> & Pick<TxActions, 'setTabTx' | 'dropSessionCursor'> & Pick<MultiDbActions, 'handleRunMultiDb'>,
) {
  const {
    t, message, settings, tabs, setTabs, tabsRef, activeTabId, activeTabIdRef, currentConnection, sqlRef, selectionRef, replaceSql, replaceSqlRange,
    pendingRun, lastRun, isRunning, startRun, endRun, holdRun, abortOf, setResultSeq, log, setVariableModal, setCacheVersion, resetGridUndo,
    fetchInfo, setFetchInfo, setQueryResult, setGridContext, setSelectedCellData, setDirtyCells, setNewRows, setDeletedRows,
    setApplySql, setApplyError, closeCursor, setTabTx, handleRunMultiDb, tabActionsRef, gridActiveRef, dropSessionCursor, requestLogin,
    connections, multiTargetsOf,
  } = s;

  // SQL 포맷팅. 선택 영역이 있으면 그 영역만 포맷팅한다
  const handleFormat = async () => {
    const full = sqlRef.current;
    const { selectedText, start, end } = selectionRef.current;
    const ranged =
      !!selectedText.trim() && start !== undefined && end !== undefined && full.slice(start, end) === selectedText;
    const tab = tabs.find((x) => x.id === activeTabId);
    try {
      const res = await postJson('/api/query/format', {
        sql: ranged ? selectedText : full,
        ...formatKindsOf(tab?.kind === 'multi' ? multiTargetsOf(tab) : currentConnection ? [currentConnection] : [], connections),
        mode: settings.editor.formatMode,
      });
      if (!res.ok) return;
      const data = await res.json();
      // 응답을 기다리는 동안 내용이 바뀌었으면 엉뚱한 곳을 덮어쓰지 않도록 버린다
      if (sqlRef.current !== full) return;
      if (ranged) {
        replaceSqlRange(start!, end!, fitSelection(full, start!, selectedText, data.formatted));
      } else {
        replaceSql(data.formatted);
      }
    } catch (err) {
      console.error('Format failed:', err);
    }
  };

  // 변수 바인딩 추출 확인
  const handleCheckVariables = async () => {
    try {
      const res = await postJson('/api/variables/extract', { sql: sqlRef.current, kind: currentConnection ? dbKindFromUrl(currentConnection.connection_url) : undefined });
      if (res.ok) {
        const data = await res.json();
        if (data.variables && data.variables.length > 0) {
          setVariableModal({ isOpen: true, variables: data.variables });
        } else {
          message.info(t('app.noVariables'));
        }
      }
    } catch (err) {
      console.error('Extract variables failed:', err);
    }
  };

  // ---- 쿼리 실행 (DataGrip 방식): 선택 영역 > 커서가 있는 문장 / 스크립트 전체 / Explain
  const resolveRunText = (mode: RunMode): string => {
    const { selectedText, offset } = selectionRef.current;
    const sql = sqlRef.current;
    if (selectedText.trim()) return selectedText;
    if (mode === 'script') return sql;
    const kind = currentConnection ? dbKindFromUrl(currentConnection.connection_url) : null;
    return statementAtOffset(sql, offset, splitOptionsFor(kind))?.text ?? '';
  };

  // overrideText: 에디터 대신 이 SQL 을 실행한다 (실행 기록에서 다시 실행)
  // newResult: 보고 있는 결과 그리드를 남기고 새 결과 그리드(Result N)에 결과를 받는다
  const handleRun = async (mode: RunMode = 'statement', overrideText?: string, newResult = false) => {
    // 멀티 DB 탭은 대상 DB 들에 실행한다
    if (tabs.find((x) => x.id === activeTabId)?.kind === 'multi') {
      await handleRunMultiDb(mode);
      return;
    }
    if (!currentConnection || isRunning) return;
    // 비밀번호를 저장하지 않는 접속: 이번 실행에서 아직 입력받지 않았으면 입력 창을 띄우고, 접속하면 이어서 실행한다
    if (currentConnection.login_required) {
      requestLogin(currentConnection, [mode, overrideText, newResult]);
      return;
    }
    const text = overrideText ?? resolveRunText(mode);
    if (!text.trim()) {
      message.warning(t('app.nothingToRun'));
      return;
    }
    if (mode === 'explain' && !explainPlan(dbKindFromUrl(currentConnection.connection_url), text)) {
      message.warning(t('app.explainUnsupported'));
      return;
    }

    // 변수 바인딩 감지 시 모달 (입력 후 같은 실행을 이어서 수행)
    try {
      const varRes = await postJson('/api/variables/extract', { sql: text, kind: dbKindFromUrl(currentConnection.connection_url) });
      if (varRes.ok) {
        const varData = await varRes.json();
        if (varData.variables && varData.variables.length > 0) {
          pendingRun.current = { mode, text, newResult };
          setVariableModal({ isOpen: true, variables: varData.variables });
          return;
        }
      }
    } catch {
      // 변수 검출 실패 시 그대로 실행
    }

    await runResolved(mode, text, {}, newResult);
  };

  /** 실행한 텍스트의 문서 내 시작 오프셋: 선택 영역 > 커서가 있는 문장 > 처음 나오는 위치. 없으면 null */
  const locateRunText = (text: string, kind: DatabaseKind): number | null => {
    const doc = sqlRef.current;
    const { start, end, offset } = selectionRef.current;
    if (start !== undefined && end !== undefined && doc.slice(start, end) === text) return start;
    const at = statementAtOffset(doc, offset, splitOptionsFor(kind));
    if (at && at.text === text) return at.start;
    const i = doc.indexOf(text);
    return i >= 0 ? i : null;
  };
  /** 앞쪽 공백 길이 (선택 영역이 공백/줄바꿈으로 시작하면 실제 문장 시작에 표시) */
  const leadingSpace = (s: string) => s.length - s.trimStart().length;

  // variables: 변수 바인딩 모달에서 입력한 값 (변수명 → 값)
  const runResolved = async (mode: RunMode, text: string, variables: Record<string, string>, newResult = false) => {
    if (!currentConnection) return;
    const kind: DatabaseKind = dbKindFromUrl(currentConnection.connection_url);

    const split = mode === 'script' ? splitStatements(text, splitOptionsFor(kind)) : null;
    const statements = split
      ? split.map((s) => s.text)
      : mode === 'explain'
        ? [explainPlan(kind, text)?.main ?? text]
        : [text];
    // 오류 마킹 위치: 실행한 텍스트가 문서의 어디서 시작하는지 (찾지 못하면 표시하지 않는다)
    const runBase = locateRunText(text, kind);
    const offsetOf = (i: number): number | undefined =>
      runBase === null ? undefined : runBase + (split ? split[i].start : leadingSpace(text));
    const explainPre = mode === 'explain' ? explainPlan(kind, text)?.pre ?? [] : [];
    if (statements.length === 0) return;

    // 위험 쿼리 확인 (운영 환경 DML, WHERE 없는 UPDATE/DELETE)
    if (mode !== 'explain') {
      const env = currentConnection.environment;
      const envName = typeof env.level === 'string' ? env.level : env.level.custom;
      // 조회가 아닌 문장 판정은 서버의 읽기 전용 기준과 같다 (확인이 필요한 환경에서만 묻는다)
      const writes = settings.exec.confirmDml && env.require_confirmation_for_dml ? await classifyWrites(kind, statements) : [];
      for (const [i, st] of statements.entries()) {
        if (
          settings.exec.warnNoWhere &&
          isUnboundedWrite(st) &&
          !(await message.confirm({ message: t('app.confirmNoWhere', { sql: preview(st) }), envs: [envBadgeOf(currentConnection)], danger: true }))
        ) {
          return;
        }
        if (
          settings.exec.confirmDml &&
          env.require_confirmation_for_dml &&
          writes[i] &&
          !(await message.confirm({ message: t('app.confirmDml', { env: envName, sql: preview(st) }), envs: [envBadgeOf(currentConnection)], danger: true }))
        ) {
          return;
        }
      }
    }

    // 수동 커밋 모드: 이 탭의 전용 세션에서 실행한다 (커넥션 풀을 쓰지 않음)
    const runTabId = activeTabId;
    const runTab = tabs.find((x) => x.id === runTabId);
    const txSession = runTab && txModeOf(runTab, currentConnection) === 'manual' ? runTabId : undefined;

    // 새 결과 그리드: 이전 결과의 커서는 열어 둔 채 연결을 하나 더 쓴다. 가용 연결(최대 연결 수)을 모두 쓰는 중이면
    // 임시 연결을 더 열지 묻는다. 열기로 하면 그 실행만 임시 연결로 하고, 그 결과(커서)를 닫으면 임시 연결도 닫힌다
    let extraConnection = false;
    if (newResult && !txSession) {
      const pool = await postJson('/api/pool/status', { connection_url: currentConnection.connection_url, connection_id: currentConnection.id })
        .then((r) => (r.ok ? (r.json() as Promise<PoolStatus>) : null))
        .catch(() => null);
      const used = pool ? pool.in_use + (pool.fetching ?? 0) : 0;
      if (pool && used >= pool.max_size) {
        const ok = await message.confirm({
          title: t('result.extraConnTitle'),
          message: t('result.extraConn', { used, max: pool.max_size, name: currentConnection.name }),
          envs: [envBadgeOf(currentConnection)],
          confirmLabel: t('result.extraConnConfirm'),
        });
        if (!ok) return;
        extraConnection = true;
      }
    }

    // 수동 커밋 세션은 결과 커서가 하나뿐이다: 세션에서 실행하면 서버가 이전 세션 결과의 커서를 닫으므로
    // 그 결과 그리드(보고 있는 결과나 보관 중인 결과)는 더 불러오지 않는다 (자동 커밋으로 연 풀 커서는 그대로)
    if (txSession) {
      dropSessionCursor();
      updateSlots(runTabId, (tab) => dropStoredCursors(tab, true));
    }

    const controller = new AbortController();
    startRun(runTabId, controller);
    // 결과를 받을 때 이 탭이 활성 탭이 아니면(다른 창/탭을 보는 중) 결과를 탭 상태에 넣어 두고, 다시 열 때 보여 준다
    const isLive = () => activeTabIdRef.current === runTabId;
    let ranLast: { text: string; variables: Record<string, string> } | null = null;
    // 새 실행: 이전 실행의 오류 표시와 실행 표시(완료 표시 포함)를 지운다
    setTabRunError(runTabId, null);
    setTabRunMarks(runTabId, null);
    setTabs((prev) => prev.map((x) => (x.id === runTabId && x.cancelReport ? { ...x, cancelReport: null } : x)));
    const errors: RunError[] = [];
    // 실행 표시: 실행 중인 문장은 회전, 성공한 문장은 완료, 실패한 문장은 오류 표시만 남긴다
    let marks: RunMark[] = [];
    const markRunning = (offset: number | undefined) => {
      if (offset === undefined) return;
      marks = [...marks, { offset, state: 'running' }];
      setTabRunMarks(runTabId, marks);
    };
    const settleRunning = (ok: boolean) => {
      if (!marks.some((m) => m.state === 'running')) return;
      marks = ok
        ? marks.map((m) => (m.state === 'running' ? { ...m, state: 'done' as const } : m))
        : marks.filter((m) => m.state !== 'running');
      setTabRunMarks(runTabId, marks.length ? marks : null);
    };

    // 취소한 실행이 실제로 어떻게 끝났는지 결과 영역과 Console Output 에 남긴다
    let current = 0;
    let done = 0;
    let reported = false;
    const reportCancel = (item: CancelItem, sql: string) => {
      reported = true;
      const script = statements.length > 1 ? { total: statements.length, at: item.state === 'notRun' ? null : current + 1, done, failed: errors.length } : null;
      const report = cancelReport(item, script, !!txSession, t);
      setTabs((prev) => prev.map((x) => (x.id === runTabId ? { ...x, cancelReport: report } : x)));
      log({ kind: 'cancel', sql, error: cancelReportText(report), warn: report.warn });
      return report;
    };

    try {
      let last: QueryResult | null = null;
      let lastSql = '';
      let lastCursor: string | null = null;
      let ranDdl = false;
      for (let i = 0; i < statements.length; i++) {
        let failure: string | null = null;
        current = i;
        // 앞 문장의 응답을 읽는 동안 취소했으면 다음 문장을 보내지 않는다
        if (wasCancelled(controller)) reportCancel({ state: 'notRun' }, statements[i]);
        throwIfCancelled(controller);
        markRunning(offsetOf(i));
        holdRun(runTabId, controller, runsToCompletion(kind, statements[i]));
        const res = await postJson('/api/query/execute', {
          targets: [
            {
              id: currentConnection.id,
              kind,
              connection_url: currentConnection.connection_url,
              sql: statements[i],
              pre_statements: explainPre,
              variables,
            },
          ],
          fetch_size: settings.exec.fetchSize > 0 ? settings.exec.fetchSize : undefined,
          tx_session: txSession,
          run_id: newRunId(controller),
          timeout_secs: settings.exec.queryTimeoutSec > 0 ? settings.exec.queryTimeoutSec : undefined,
          history: true,
          extra_connection: extraConnection || undefined,
        }, controller.signal);
        // 사용자가 취소했으면 결과를 보여 주지 않고 끝낸다 (서버가 DB 쪽에서 문장을 멈춘 뒤 응답).
        // 어떻게 끝났는지 표시하고, "취소됨"과 사실이 다르면(이미 반영됨, 이전 변경까지 롤백됨 등) 따로 알린다
        if (wasCancelled(controller)) {
          const first = res.ok ? (await outcomesOf(res))[0] : undefined;
          // 취소하기 전에 끝난 조회의 결과는 보여 주지 않으므로 커서를 닫는다
          if (first?.cursor_id) closeCursor(first.cursor_id);
          const notice = cancelledNotice(first, !!tabsRef.current?.find((x) => x.id === runTabId)?.txPending);
          if (typeof first?.tx_pending === 'boolean') setTabTx(runTabId, { txPending: first.tx_pending });
          const sql: string = first?.executed_sql ?? statements[i];
          if (notice?.kind === 'finished') {
            log({ kind: 'query', sql, ms: dbTimeOf(first.data), rows: 0, affected: notice.affected });
          }
          const report = reportCancel(cancelItemOf(first), notice?.kind === 'finished' ? '' : sql);
          if (notice?.kind === 'finished') {
            message.warning(t(txSession ? 'run.finishedBeforeCancelTx' : 'run.finishedBeforeCancel', { n: notice.affected }));
          } else if (notice?.kind === 'sessionLost') {
            message.warning(t('tx.sessionReset'));
          } else if (notice) {
            setTabRunError(runTabId, [...errors, { title: report.title, detail: localizeServerNote(notice.text, t), offset: offsetOf(i) }]);
          }
        }
        throwIfCancelled(controller);

        if (!res.ok) {
          failure = `HTTP ${res.status}`;
        } else {
          const first = (await outcomesOf(res))[0];
          if (typeof first?.tx_pending === 'boolean') setTabTx(runTabId, { txPending: first.tx_pending });
          // 수동 커밋 세션의 연결 상태를 알 수 없어 서버가 세션을 닫았다 (커밋하지 않은 변경은 롤백됨)
          if (first?.tx_reset) message.warning(t('tx.sessionReset'));
          const executedSql: string = first?.executed_sql ?? statements[i];
          if (first?.success && first.data) {
            last = mode === 'explain' ? { ...first.data, explain: true } : first.data;
            if (/^\s*(create|alter|drop|truncate|rename|comment)\b/i.test(statements[i])) ranDdl = true;
            // 스크립트에서 이전 문장의 커서는 결과가 버려지므로 닫는다
            if (lastCursor && lastCursor !== first.cursor_id) closeCursor(lastCursor);
            lastCursor = first.cursor_id ?? null;
            // 수동 커밋 세션의 커서: 다음 세션 실행/커밋/롤백에 서버가 닫는다
            if (txSession && lastCursor) markSessionCursor(lastCursor);
            lastSql = statements[i];
            ranLast = { text: statements[i], variables };
            if (isLive()) lastRun.current = ranLast;
            log({
              kind: 'query',
              sql: executedSql,
              // Console Output 에는 순수 쿼리 수행 시간 (DB 동작 시간)
              ms: dbTimeOf(first.data),
              rows: first.data.total_rows,
              affected: first.data.affected_rows,
            });
          } else {
            failure = first?.error ? localizeServerNote(first.error, t) : t('ds.errUnknown');
            log({ kind: 'error', sql: executedSql, error: failure ?? '' });
          }
        }

        settleRunning(!failure);
        if (!failure) done++;
        if (failure) {
          // 팝업 대신 에디터 아래에 표시한다 (스크립트에서 계속 실행하면 오류가 쌓인다)
          errors.push({
            title: mode === 'script' ? t('app.scriptFailedTitle', { i: i + 1, n: statements.length }) : t('app.queryFailedTitle'),
            detail: failure,
            offset: offsetOf(i),
          });
          setTabRunError(runTabId, [...errors]);
          if (mode !== 'script' || settings.exec.scriptStopOnError) break;
        }
        if (isStopping(controller)) break;
      }

      // 스키마가 바뀌었을 수 있으므로 캐시를 백그라운드로 갱신하고 트리를 다시 읽는다
      if (ranDdl) {
        postJson('/api/cache/refresh', { kind, connection_url: currentConnection.connection_url, connection_id: currentConnection.id })
          .then(() => setCacheVersion((v) => v + 1))
          .catch(() => undefined);
      }

      if (last && !isLive()) {
        // 백그라운드 실행: 결과를 탭에 넣어 둔다 (이전 결과의 커서는 닫는다). 그리드 편집 상태는 새 결과로 비운다
        // 새 결과 그리드에 받으면 이전 결과를 보관한다 (그 커서는 열어 둔다)
        const result = last;
        const prev = tabsRef.current?.find((x) => x.id === runTabId);
        const slot = newResult && prev ? openNewSlot(prev) : null;
        slot?.closeCursors.forEach(closeCursor);
        if (!slot && prev?.cursorId && prev.cursorId !== lastCursor) closeCursor(prev.cursorId);
        setTabs((list) =>
          list.map((x) =>
            x.id === runTabId
              ? {
                  ...x,
                  ...(slot ? { resultId: slot.tab.resultId, resultNo: slot.tab.resultNo, resultSlots: slot.tab.resultSlots, gridActive: null } : {}),
                  result,
                  cursorId: lastCursor,
                  hasMore: !!lastCursor,
                  gridContext: null,
                  dirtyCells: {},
                  newRows: [],
                  deletedRows: [],
                  selectedCell: null,
                  applySql: null,
                  applyError: null,
                  lastRun: ranLast ?? x.lastRun,
                  freshResult: result.columns.length > 0,
                }
              : x,
          ),
        );
        if (mode !== 'explain') loadGridContext(lastSql, runTabId, slot?.tab.resultId);
      } else if (last) {
        // 새 결과 그리드: 보고 있는 결과(실시간 state 의 최신 값)를 보관하고 새 결과를 보고 있는 결과로 둔다 (이전 커서는 열어 둔다)
        const cur = tabsRef.current?.find((x) => x.id === runTabId);
        const slot = newResult && cur && tabActionsRef.current ? openNewSlot(tabActionsRef.current.liveOf(cur)) : null;
        if (slot) {
          slot.closeCursors.forEach(closeCursor);
          setTabs((list) =>
            list.map((x) =>
              x.id === runTabId ? { ...x, resultId: slot.tab.resultId, resultNo: slot.tab.resultNo, resultSlots: slot.tab.resultSlots } : x,
            ),
          );
          gridActiveRef.current = null;
        } else if (fetchInfo.cursorId && fetchInfo.cursorId !== lastCursor) {
          // 이전 결과의 커서는 더 이상 필요 없다
          closeCursor(fetchInfo.cursorId);
        }
        setFetchInfo({ cursorId: lastCursor, hasMore: !!lastCursor, loading: false });
        setQueryResult(last);
        // 조회문(컬럼이 있는 결과)을 받으면 하단 패널을 결과 그리드로 전환한다 (콘솔을 보고 있어도)
        if (last.columns.length > 0) setResultSeq((n) => n + 1);
        // 새 결과: JSON View 를 비우고, 그리드가 선택을 유지하면 그 셀의 새 값으로 다시 채운다
        setSelectedCellData(null);
        resetGridUndo();
        setDirtyCells({});
        setNewRows([]);
        setDeletedRows(new Set());
        setApplySql(null);
        setApplyError(null);
        setGridContext(null);
        if (mode !== 'explain') loadGridContext(lastSql, runTabId, slot?.tab.resultId);
      }
    } catch (err) {
      if (controller.signal.aborted && !reported) {
        // 취소했지만 실행 응답을 받지 못해 요청을 끊었다: 취소됐는지 알 수 없다
        reportCancel(cancelItemOf(null, lostReasonOf(controller)), statements[current]);
      } else if ((err as { name?: string })?.name !== 'AbortError') {
        console.error('Execute query failed:', err);
        setTabRunError(runTabId, [...errors, { title: t('app.queryFailedTitle'), detail: String(err) }]);
      }
    } finally {
      // 취소·예외로 끝난 문장의 실행 중 표시를 지운다
      settleRunning(false);
      endRun(runTabId);
    }
  };

  // 탭의 실행 오류 표시 (null = 지움)
  const setTabRunError = (id: string, runError: RunError[] | null) =>
    setTabs((prev) => prev.map((x) => (x.id === id && x.runError !== runError ? { ...x, runError } : x)));

  /** 탭의 결과 그리드 목록을 바꾸고, 닫아야 할 커서를 닫는다 (보관 중인 결과만 바꾸는 동작에 쓴다) */
  const updateSlots = (tabId: string, change: (tab: TabState) => { tab: TabState; closeCursors: string[] }) => {
    const cur = tabsRef.current?.find((x) => x.id === tabId);
    if (!cur) return;
    const { tab, closeCursors } = change(cur);
    closeCursors.forEach(closeCursor);
    if (tab.resultSlots !== cur.resultSlots) setTabs((list) => list.map((x) => (x.id === tabId ? { ...x, resultSlots: tab.resultSlots } : x)));
  };

  // 탭의 실행 표시 (null = 지움)
  const setTabRunMarks = (id: string, runMarks: RunMark[] | null) =>
    setTabs((prev) => prev.map((x) => (x.id === id && x.runMarks !== runMarks ? { ...x, runMarks } : x)));

  // 실행 취소: 서버에 DB 쪽 취소를 요청한다 (응답이 늦으면 요청을 끊는다)
  const handleCancel = () => cancelRun(abortOf(activeTabId));

  // 결과를 만든 SQL 이 단일 테이블 SELECT 인지, PK 는 무엇인지 서버에 문의.
  // 응답이 왔을 때 그 탭이 활성 탭이 아니면 탭 상태에 넣어 둔다
  // slotId: 문맥을 넣을 결과 그리드 (없으면 그 탭이 지금 보고 있는 결과). 응답이 오기 전에 결과를 바꿨으면 원래 결과에 넣는다
  const loadGridContext = async (sqlText: string, tabId: string = activeTabId, slotId?: string) => {
    if (!currentConnection) return;
    const target = slotId ?? tabsRef.current?.find((x) => x.id === tabId)?.resultId;
    // 같은 결과 그리드에서 연달아 실행하면 앞 실행의 응답이 늦게 와서 새 결과의 PK 정보를 덮어쓸 수 있다: 마지막 요청만 반영.
    // 새 결과 그리드에 실행한 경우는 결과마다 따로 센다 (이전 결과의 응답도 그 결과에 들어간다)
    const seqKey = `${tabId}:${target ?? ''}`;
    const seq = (gridContextSeq.get(seqKey) ?? 0) + 1;
    gridContextSeq.set(seqKey, seq);
    const put = (ctx: GridContext | null) => {
      if (gridContextSeq.get(seqKey) !== seq) return;
      const tab = tabsRef.current?.find((x) => x.id === tabId);
      if (tab && target && tab.resultId !== target) {
        setTabs((list) =>
          list.map((x) =>
            x.id === tabId ? { ...x, resultSlots: x.resultSlots.map((r) => (r.id === target ? { ...r, gridContext: ctx } : r)) } : x,
          ),
        );
      } else if (activeTabIdRef.current === tabId) setGridContext(ctx);
      else setTabs((list) => list.map((x) => (x.id === tabId ? { ...x, gridContext: ctx } : x)));
    };
    try {
      const res = await postJson('/api/grid/context', {
        sql: sqlText,
        kind: dbKindFromUrl(currentConnection.connection_url),
        connection_url: currentConnection.connection_url,
        connection_id: currentConnection.id,
      });
      if (res.ok) put(await res.json());
    } catch {
      put(null);
    }
  };

  return { handleFormat, handleCheckVariables, resolveRunText, handleRun, runResolved, setTabRunError, handleCancel, loadGridContext };
}

export type QueryActions = ReturnType<typeof createQueryActions>;
