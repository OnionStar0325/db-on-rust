import { describe, expect, it } from 'vitest';
import type { MessageKey, TFunction } from '../i18n';
import { en } from '../i18n/locales/en';
import { ko } from '../i18n/locales/ko';
import { cancelItemOf, cancelReport, cancelReportText, multiCancelReport } from './cancelReport';

const tOf = (dict: Record<MessageKey, string>): TFunction => (key, params) =>
  dict[key].replace(/\{(\w+)\}/g, (_, k: string) => String(params?.[k] ?? `{${k}}`));
const tEn = tOf(en);
const tKo = tOf(ko);
const rows = { success: true, data: { columns: [{}], affected_rows: 0 } };
const dml = { success: true, data: { columns: [], affected_rows: 3 } };
const stopped = { success: false, error: 'Cancelled by user' };
const waiting = { success: false, error: `Cancelled by user. ${en['server.stillWaiting']}` };
const oraError = { success: false, error: 'ORA-00942: table or view does not exist' };

describe('cancelItemOf', () => {
  it('says cancelled only when the database stopped the statement', () => {
    expect(cancelItemOf(stopped).state).toBe('cancelled');
    expect(cancelItemOf(rows).state).toBe('finished');
    expect(cancelItemOf(dml)).toMatchObject({ state: 'finished', affected: 3 });
    expect(cancelItemOf(waiting).state).toBe('stopping');
    expect(cancelItemOf(oraError).state).toBe('failed');
    expect(cancelItemOf({ success: false, error: 'Query timed out after 5 s and was cancelled' }).state).toBe('failed');
    expect(cancelItemOf({ success: false, error: 'Cancelled by userland' }).state).toBe('failed');
    expect(cancelItemOf({ success: false, error: 'The commit could not be confirmed: x. Check the data before running this again' }).state).toBe('unknown');
    expect(cancelItemOf(undefined, 'requestFailed')).toEqual({ state: 'unknown', lost: 'requestFailed' });
  });
});

describe('cancelReport', () => {
  const report = (o: Parameters<typeof cancelItemOf>[0], t = tEn, manual = false) => cancelReport(cancelItemOf(o), null, manual, t);
  it('is one short line for a plain cancel', () => {
    expect(report(stopped)).toEqual({ title: 'Run cancelled', lines: [], warn: false });
    expect(report(stopped, tKo)).toEqual({ title: '실행을 취소했습니다', lines: [], warn: false });
  });
  it('never says cancelled for a run that finished, failed or was lost', () => {
    for (const o of [rows, dml, waiting, oraError, null]) {
      expect(report(o)).toMatchObject({ warn: true });
      expect(report(o).title).not.toBe(en['run.cancelledTitle']);
      expect(report(o, tKo).title).not.toBe(ko['run.cancelledTitle']);
      expect(report(o).lines).toHaveLength(1);
    }
    expect(report(dml).lines[0]).toContain('rows affected: 3');
    expect(report(dml, tEn, true).lines[0]).toContain('uncommitted');
    expect(report(oraError).lines).toEqual([oraError.error]);
    expect(cancelReport(cancelItemOf(null, 'requestFailed'), null, false, tEn).lines[0]).toContain('did not reach');
    expect(report(null).lines[0]).toContain('did not report');
  });
  it('counts what a script ran', () => {
    const at = cancelReport(cancelItemOf(stopped), { total: 5, at: 3, done: 1, failed: 1 }, false, tEn);
    expect(at.lines).toEqual(['Cancelled while statement 3 of 5 in the script was running. Earlier statements: 1 succeeded, 1 failed. Not run: 2.']);
    const between = cancelReport({ state: 'notRun' }, { total: 5, at: null, done: 2, failed: 0 }, false, tEn);
    expect(cancelReportText(between)).toBe('Run cancelled\nScript of 5 statements: 2 succeeded, 0 failed, 3 not run.');
  });
});

describe('multiCancelReport', () => {
  const of = (...list: [string, Parameters<typeof cancelItemOf>[0]][]) =>
    multiCancelReport(list.map(([name, o]) => ({ name, item: cancelItemOf(o), script: null })), false, tKo);
  it('tells all, some and none apart', () => {
    expect(of(['A', stopped], ['B', stopped])).toEqual({ title: 'DB 2개에서 모두 실행을 취소했습니다', lines: ['A: 취소했습니다.', 'B: 취소했습니다.'], warn: false });
    const some = of(['A', stopped], ['B', rows], ['C', oraError], ['D', null]);
    expect(some).toMatchObject({ title: 'DB 4개 중 1개에서만 실행을 취소했습니다', warn: true });
    expect(some.lines[1]).toBe('B: 취소하기 전에 실행이 끝났습니다. 결과는 표시하지 않습니다.');
    expect(some.lines[2]).toContain('ORA-00942');
    expect(of(['A', dml], ['B', rows]).title).toBe('취소된 DB가 없습니다');
  });
});
