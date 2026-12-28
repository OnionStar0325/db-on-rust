import { describe, expect, it } from 'vitest';
import { cancelledNotice } from './runCancel';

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
