import { afterEach, describe, expect, it, vi } from 'vitest';
import { postJson } from './api';
import { cancelRun, cancelledNotice, holdCancel, isStopping, lostReasonOf, newRunId, stopAfterStatement, wasCancelled } from './runCancel';

vi.mock('./api', () => ({ postJson: vi.fn(() => Promise.resolve(new Response(null, { status: 204 }))) }));
afterEach(() => vi.clearAllMocks());

describe('holdCancel', () => {
  it('ignores every cancel while a statement cannot be cancelled, and allows it again afterwards', () => {
    const run = new AbortController();
    const id = newRunId(run);
    holdCancel(run, true);
    cancelRun(run);
    expect(wasCancelled(run)).toBe(false);
    expect(run.signal.aborted).toBe(false);
    expect(postJson).not.toHaveBeenCalled();
    holdCancel(run, false);
    cancelRun(run);
    expect(wasCancelled(run)).toBe(true);
    expect(postJson).toHaveBeenCalledWith('/api/query/cancel', { run_id: id });
  });
  it('can stop a script after the statement without cancelling it', () => {
    const run = new AbortController();
    holdCancel(run, true);
    stopAfterStatement(run);
    expect([isStopping(run), wasCancelled(run)]).toEqual([true, false]);
  });
});

describe('lostReasonOf', () => {
  it('knows whether the cancel request reached the server', async () => {
    const [sent, lost] = [new AbortController(), new AbortController()];
    newRunId(sent);
    newRunId(lost);
    cancelRun(sent);
    vi.mocked(postJson).mockRejectedValueOnce(new TypeError('Failed to fetch'));
    cancelRun(lost);
    await vi.waitFor(() => expect(lost.signal.aborted).toBe(true));
    expect([lostReasonOf(sent), lostReasonOf(lost)]).toEqual(['noAnswer', 'requestFailed']);
    expect(sent.signal.aborted).toBe(false);
  });
});

describe('cancelledNotice', () => {
  const dml = { columns: [], affected_rows: 3 };
  it('stays quiet when the statement was really cancelled', () => {
    expect(cancelledNotice(undefined, true)).toBeNull();
    expect(cancelledNotice({ success: false, error: 'Cancelled by user' }, true)).toBeNull();
    expect(cancelledNotice({ success: true, data: { columns: [{}], affected_rows: 0 } }, false)).toBeNull();
  });
  it('says so when the statement finished before the cancel', () => {
    expect(cancelledNotice({ success: true, data: dml }, false)).toEqual({ kind: 'finished', affected: 3 });
  });
  it('reports a closed session only when there were uncommitted changes', () => {
    const closed = { success: false, error: 'Cancelled by user. The session connection was closed', tx_reset: true };
    expect(cancelledNotice(closed, true)).toEqual({ kind: 'sessionLost' });
    expect(cancelledNotice(closed, false)).toBeNull();
  });
  it('shows what the server adds to the cancel', () => {
    expect(cancelledNotice({ success: false, error: 'Cancelled by user. It may still finish' }, false)).toEqual({
      kind: 'note',
      text: 'Cancelled by user. It may still finish',
    });
  });
});
