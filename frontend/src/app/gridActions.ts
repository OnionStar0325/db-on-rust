import type { CellDiff, DataValue, RecordField, RowDiff } from '../types';
import { postJson } from '../utils/api';
import { valuesEqual } from '../utils/dataValue';
import { dbKindFromUrl } from '../utils/dbKind';
import { editCell } from '../utils/losslessJson';
import { localizeServerNote } from '../utils/serverNotes';
import { txModeOf } from './helpers';
import type { QueryActions } from './queryActions';
import type { AppState } from './state';
import type { TxActions } from './txActions';

/** 결과 그리드 편집: 셀 수정/행 추가/행 삭제를 모아 SQL 로 미리 보고(Dry-Run) DB 에 적용한다 */
export function createGridActions(s: AppState & Pick<TxActions, 'setTabTx' | 'dropSessionCursor'> & Pick<QueryActions, 'runResolved'>) {
  const {
    t, message, tabs, activeTabId, currentConnection, queryResult, gridContext, dirtyCells, setDirtyCells, newRows, setNewRows,
    deletedRows, setDeletedRows, setSelectedCellData, setApplySql, setApplyStatements, setApplyStep, setApplyError, setApplyPreviewing, applyPreviewSeq, pendingCount, editable, handleRevert, settings,
    applying, setApplying, applyIdRef, setApplyModalOpen, lastRun, log, setTabTx, runResolved, pushGridUndo, dropSessionCursor,
  } = s;

  // 그리드 셀 변경 핸들러
  const handleCellChange = (rowIndex: number, colName: string, originalVal: DataValue, newVal: DataValue) => {
    const key = `${rowIndex}_${colName}`;
    // 함수형 갱신: 붙여넣기처럼 한 번에 여러 셀을 바꿔도 앞선 변경이 사라지지 않게 한다
    setDirtyCells((prev) => {
      const nextDirty = { ...prev };
      if (valuesEqual(originalVal, newVal)) delete nextDirty[key]; // 원래 값으로 되돌리면 변경 대상에서 제외
      else nextDirty[key] = { original: originalVal, current: newVal };
      return nextDirty;
    });

    // 변경된 셀을 우측 패널의 선택값으로도 동기화
    setSelectedCellData((prev) =>
      prev
        ? { colName, value: newVal, record: prev.record.map((f) => (f.name === colName ? { ...f, value: newVal } : f)) }
        : prev,
    );
  };

  // 셀 클릭 시 우측 패널(JSON View / Script)과 실시간 연동.
  // 패널을 감춰 두었으면 열지 않는다 (사용자가 감춘 상태를 유지)
  const handleSelectCell = (colName: string, value: DataValue, record: RecordField[]) => {
    setSelectedCellData({ colName, value, record });
  };

  // 대기 중인 변경(DELETE → UPDATE → INSERT 순)을 diff 로 변환
  // WHERE 는 PK, PK 를 모르면 행 전체의 원본 값(Json/Bytes 제외)
  const buildDiffs = (): { diffs: RowDiff[]; error: string | null } => {
    if (!queryResult || !gridContext?.table) return { diffs: [], error: t('app.notEditable') };

    const cols = queryResult.columns;
    const kind = dbKindFromUrl(currentConnection!.connection_url);
    const cell = (v: DataValue, i: number, key = false) => editCell(v, cols[i], kind, key);
    const colIndex = (name: string) => cols.findIndex((c) => c.name.toLowerCase() === name.toLowerCase());
    const pkNames = gridContext.primary_keys.map((pk) => cols[colIndex(pk)]?.name).filter(Boolean) as string[];
    const pkComplete = gridContext.primary_keys.length > 0 && pkNames.length === gridContext.primary_keys.length;
    // 키 컬럼이 있는 테이블인데 결과에 일부만 있으면 행을 특정할 수 없다
    if (gridContext.primary_keys.length > 0 && !pkComplete) {
      return { diffs: [], error: t('grid.keyMissing', { keys: gridContext.primary_keys.filter((pk) => colIndex(pk) < 0).join(', ') }) };
    }

    const keyOf = (original: DataValue[]): Record<string, DataValue> | null => {
      const keyCols = pkComplete
        ? pkNames
        : cols.filter((_, i) => original[i].type !== 'Json' && original[i].type !== 'Bytes').map((c) => c.name);
      if (keyCols.length === 0) return null;
      return Object.fromEntries(keyCols.map((n) => [n, cell(original[colIndex(n)], colIndex(n), true)]));
    };

    const base = { table_name: gridContext.table, schema_name: gridContext.schema ?? undefined };
    const diffs: RowDiff[] = [];

    // DELETE
    for (const row of [...deletedRows].sort((x, y) => x - y)) {
      const original = queryResult.rows[row]?.values;
      if (!original) continue;
      const pk = keyOf(original);
      if (!pk) return { diffs: [], error: t('app.notEditable') };
      diffs.push({ ...base, action: 'Delete', primary_keys: pk, changed_cells: [], insert_values: {} });
    }

    // UPDATE (삭제 예정 행의 수정은 무시)
    const byRow = new Map<number, CellDiff[]>();
    for (const [key, item] of Object.entries(dirtyCells)) {
      const sep = key.indexOf('_'); // 행 번호는 숫자이므로 첫 '_' 이후가 컬럼명 (컬럼명에 '_' 가능)
      const row = Number(key.slice(0, sep));
      if (deletedRows.has(row)) continue;
      const cells = byRow.get(row) ?? [];
      const column = key.slice(sep + 1);
      const i = colIndex(column);
      cells.push({ column_name: column, original_value: cell(item.original, i, true), new_value: cell(item.current, i) });
      byRow.set(row, cells);
    }
    for (const [row, cells] of byRow) {
      const original = queryResult.rows[row]?.values;
      if (!original) continue;
      const pk = keyOf(original);
      if (!pk) return { diffs: [], error: t('app.notEditable') };
      diffs.push({ ...base, action: 'Update', primary_keys: pk, changed_cells: cells, insert_values: {} });
    }

    // INSERT (NULL 인 컬럼은 생략해서 DB 기본값/자동 증가가 적용되게 함)
    for (const values of newRows) {
      const insert: Record<string, DataValue> = {};
      cols.forEach((c, i) => {
        if (values[i] && values[i].type !== 'Null') insert[c.name] = cell(values[i], i);
      });
      diffs.push({ ...base, action: 'Insert', primary_keys: {}, changed_cells: [], insert_values: insert });
    }

    return { diffs, error: null };
  };

  const callGridApply = async (diffs: RowDiff[], dryRun: boolean, applyId?: string) => {
    // 수동 커밋 모드: 탭의 세션 트랜잭션 안에서 실행하고 커밋하지 않는다
    const tab = tabs.find((x) => x.id === activeTabId);
    const txSession = !dryRun && tab && txModeOf(tab, currentConnection) === 'manual' ? tab.id : undefined;
    const res = await postJson('/api/grid/apply', {
      kind: dbKindFromUrl(currentConnection!.connection_url),
      connection_url: currentConnection!.connection_url,
      connection_id: currentConnection!.id,
      diffs,
      dry_run: dryRun,
      tx_session: txSession,
      apply_id: applyId,
      // 문장 재사용: UPDATE 를 바인드 변수 방식으로 (미리보기와 실행이 같은 문장)
      reuse_statements: !!settings.exec.applyReuse,
    });
    const data = (await res.json()) as {
      statements: { sql: string; affected: number }[];
      committed: boolean;
      error: string | null;
      tx_pending?: boolean;
      tx_reset?: boolean;
    };
    if (data.error) data.error = localizeServerNote(data.error, t);
    if (txSession && typeof data.tx_pending === 'boolean') setTabTx(txSession, { txPending: data.tx_pending });
    // 세션에서 실행하면 서버가 세션의 결과 커서를 닫는다: 더 불러오기를 끈다
    if (txSession) dropSessionCursor();
    // 수동 커밋 세션의 연결 상태를 알 수 없어 서버가 세션을 닫았다 (커밋하지 않은 변경은 롤백됨)
    if (data.tx_reset) message.warning(t('tx.sessionReset'));
    return data;
  };

  // Apply SQL 역생성 (미리보기)
  const triggerApplySqlGeneration = async () => {
    const seq = ++applyPreviewSeq.current;
    setApplyPreviewing(false);
    if (!queryResult || !currentConnection) return;
    setApplyStep(null);
    if (pendingCount === 0) {
      setApplySql(null);
      setApplyStatements([]);
      setApplyError(null);
      return;
    }

    const { diffs, error } = buildDiffs();
    if (error) {
      setApplySql(null);
      setApplyError(error);
      return;
    }

    setApplyPreviewing(true);
    try {
      const data = await callGridApply(diffs, true);
      if (seq !== applyPreviewSeq.current) return; // 그사이 변경이 또 바뀌었다
      setApplyStatements(data.error ? [] : data.statements.map((s) => s.sql));
      setApplySql(data.error ? null : data.statements.map((s) => s.sql).join('\n'));
      setApplyError(data.error);
    } catch (err) {
      if (seq === applyPreviewSeq.current) setApplyError(String(err));
    } finally {
      if (seq === applyPreviewSeq.current) setApplyPreviewing(false);
    }
  };

  // 진행 중인 Apply 취소: 서버가 커밋 전이면 트랜잭션을 롤백하고, 그 결과는 Apply 응답으로 받는다
  const handleCancelApply = () => {
    const applyId = applyIdRef.current;
    if (!applyId || applying !== 'running') return;
    setApplying('cancelling');
    postJson('/api/grid/apply/cancel', { apply_id: applyId }).catch(() => undefined);
  };

  // Add row: 빈 행을 맨 아래에 추가
  const handleAddRow = () => {
    if (!queryResult || !editable) return;
    pushGridUndo();
    setNewRows((prev) => [...prev, queryResult.columns.map((): DataValue => ({ type: 'Null' }))]);
  };

  // Delete selected row: 새 행이면 제거, 기존 행이면 삭제 표시 토글
  // 선택 행들(셀 영역에 걸친 행 포함): 추가한 행은 제거하고, 기존 행은 삭제 표시.
  // 기존 행이 모두 이미 삭제 표시면 표시를 푼다 (한 행이면 토글)
  const handleDeleteRow = (rows: number[]) => {
    if (rows.length === 0 || !queryResult || !editable) return;
    const originalCount = queryResult.rows.length;
    const added = new Set(rows.filter((r) => r >= originalCount).map((r) => r - originalCount));
    const existing = rows.filter((r) => r < originalCount);
    pushGridUndo();
    if (added.size) setNewRows((prev) => prev.filter((_, i) => !added.has(i)));
    if (existing.length) {
      setDeletedRows((prev) => {
        const next = new Set(prev);
        const unmark = existing.every((r) => prev.has(r));
        for (const r of existing) {
          if (unmark) next.delete(r);
          else next.add(r);
        }
        return next;
      });
    }
  };

  // Apply 버튼 클릭 시 모달 열기
  const handleApplyClick = () => {
    if (pendingCount === 0) return;
    setApplyModalOpen(true);
  };

  // Apply 확정: 실제로 DB 에 반영 (트랜잭션, 행마다 정확히 1행 반영되어야 커밋)
  const handleConfirmApply = async () => {
    if (!queryResult || !currentConnection) return;
    const { diffs, error } = buildDiffs();
    if (error) {
      setApplyError(error);
      return;
    }

    if (applying !== 'idle') return; // 이미 반영 중
    // 취소할 수 있게 ID 를 붙인다. 취소해도 응답(롤백 결과)을 기다려서 표시한다
    const applyId = `apply-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
    applyIdRef.current = applyId;
    setApplying('running');
    setApplyError(null);
    // 진행 표시: 서버가 기록한 지금 실행 중인 문장 순번을 짧은 간격으로 읽는다
    setApplyStep({ current: 0, done: 0, failedAt: null });
    let polling = true;
    const poll = async () => {
      while (polling) {
        try {
          const r = await postJson('/api/grid/apply/progress', { apply_id: applyId });
          const p: { current: number | null } = await r.json();
          if (polling && typeof p.current === 'number') setApplyStep({ current: p.current, done: p.current, failedAt: null });
        } catch {
          /* 진행 표시는 보조 기능: 실패해도 적용은 계속된다 */
        }
        await new Promise((res) => setTimeout(res, 150));
      }
    };
    poll();

    try {
      const data = await callGridApply(diffs, false, applyId);
      polling = false;
      applyIdRef.current = null;
      setApplying('idle');
      // 끝난 결과로 진행 표시: 성공한 문장은 정확히 1행, 마지막 문장이 1행이 아니면 그 문장에서 실패
      const n = data.statements.length;
      const lastFailed = n > 0 && data.statements[n - 1].affected !== 1;
      setApplyStep({ current: null, done: lastFailed ? n - 1 : n, failedAt: data.error && lastFailed ? n - 1 : null });
      // 수동 커밋 세션: 오류가 없으면 반영됐지만 커밋 대기
      const inSession = typeof data.tx_pending === 'boolean';
      const applied = data.committed || (inSession && !data.error);
      data.statements.forEach((s) =>
        log({
          kind: applied ? 'apply' : 'error',
          sql: s.sql,
          affected: s.affected,
          error: applied ? undefined : '',
          uncommitted: applied && !data.committed ? true : undefined,
        }),
      );
      if (data.error) {
        log({ kind: 'error', sql: '', error: data.error });
        setApplyError(data.error);
        return; // 모달을 열어 둔 채 오류 표시 (롤백됨)
      }

      setApplyModalOpen(false);
      // 자동 증가 ID 등 DB 의 실제 상태를 보여주기 위해 마지막 쿼리를 다시 실행
      if (lastRun.current) {
        await runResolved('statement', lastRun.current.text, lastRun.current.variables);
      } else {
        handleRevert();
      }
    } catch (err) {
      setApplyError(String(err));
      setApplyStep(null);
    } finally {
      polling = false;
      if (applyIdRef.current === applyId) applyIdRef.current = null;
      setApplying('idle');
    }
  };

  return {
    handleCellChange, handleSelectCell, buildDiffs, callGridApply, triggerApplySqlGeneration,
    handleAddRow, handleDeleteRow, handleApplyClick, handleConfirmApply, handleCancelApply,
  };
}

export type GridActions = ReturnType<typeof createGridActions>;
