import { describe, expect, it } from 'vitest';
import { routineExcludeFor } from '../components/sqlLanguage';
import { routineRefAt } from './sqlAliases';
import { loadTestBuiltins } from '../testBuiltins';
import { builtinMarkdown, builtinText, builtinUrl } from './sqlBuiltins';
import { ko } from '../i18n/locales/ko';

const sets = loadTestBuiltins();

const call = (kind: Parameters<typeof routineExcludeFor>[0], name: string) => routineRefAt(`SELECT ${name}(1) FROM t`, 8, routineExcludeFor(kind));

describe('built-in functions per DBMS are not user routines', () => {
  it('excludes each DBMS built-ins from its official list', () => {
    for (const [kind, names] of [
      ['oracle', ['NVL', 'decode', 'TO_CHAR', 'SYS_CONNECT_BY_PATH', 'LISTAGG', 'REGEXP_LIKE', 'SUBSTRB', 'TIME_BUCKET']],
      ['mssql', ['LEN', 'ISNULL', 'STRING_SPLIT', 'DATETRUNC', 'JSON_VALUE', 'GREATEST']],
      ['mysql', ['GROUP_CONCAT', 'IFNULL', 'DATE_FORMAT', 'JSON_EXTRACT', 'ST_ASTEXT']],
      ['postgres', ['generate_series', 'string_agg', 'jsonb_build_object', 'to_char', 'now', 'pg_sleep']],
      ['sqlite', ['IFNULL', 'GROUP_CONCAT', 'JSON_EXTRACT', 'STRFTIME', 'TYPEOF']],
    ] as const) {
      for (const n of names) expect(call(kind, n), `${kind} ${n}`).toBeNull();
    }
  });
  it('keeps user routines, including names that are built-ins only in another DBMS', () => {
    expect(call('oracle', 'get_sal')).toMatchObject({ parts: ['get_sal'] });
    // GETDATE 는 SQL Server 빌트인. Oracle 에서는 사용자 함수일 수 있다
    expect(call('oracle', 'getdate')).toMatchObject({ parts: ['getdate'] });
    expect(call('mssql', 'getdate')).toBeNull();
    expect(call('postgres', 'nvl')).toMatchObject({ parts: ['nvl'] });
    expect(call('oracle', 'nvl')).toBeNull();
    // 스키마를 붙인 이름은 빌트인과 이름이 같아도 사용자 함수
    expect(routineRefAt('SELECT hr.nvl(1) FROM t', 11, routineExcludeFor('oracle'))).toMatchObject({ parts: ['hr', 'nvl'] });
  });
  it('unknown DBMS excludes every list', () => {
    for (const n of ['NVL', 'GETDATE', 'GROUP_CONCAT', 'GENERATE_SERIES', 'JSON_EXTRACT']) expect(call('custom', n), n).toBeNull();
  });
});

describe('built-in function text', () => {
  const t = (key: string, params?: Record<string, string | number>) =>
    (ko as Record<string, string>)[key].replace(/\{(\w+)\}/g, (_m, n) => String(params?.[n]));
  it('follows the UI language', () => {
    const f = sets.oracle.byName.get('NVL')!;
    expect(builtinText(sets.oracle, f, 'ko', t).description).toBe(f.ko);
    expect(builtinText(sets.oracle, f, 'en', t).description).toBe(f.en);
  });
  it('shows the required version, removal and documentation address', () => {
    expect(builtinText(sets.oracle, sets.oracle.byName.get('VECTOR_DISTANCE')!, 'ko', t).notes).toContain('필요한 버전: Oracle 23ai 이상');
    expect(builtinText(sets.mysql, sets.mysql.byName.get('MD5')!, 'ko', t).notes.join()).toContain('MySQL 8.4 문서까지만');
    expect(builtinUrl(sets.sqlite, sets.sqlite.byName.get('ABS')!)).toBe('https://www.sqlite.org/lang_corefunc.html');
    expect(builtinUrl(sets.mysql, sets.mysql.byName.get('MD5')!)).toBe('https://dev.mysql.com/doc/refman/8.4/en/encryption-functions.html');
  });
  it('escapes markdown in descriptions', () => {
    const f = { name: 'X', kind: 'number', forms: ['X(a)'], en: 'a * b <c> _d_', ko: '가 * 나', url: 'x.html' };
    expect(builtinMarkdown(sets.oracle, f, 'en', t, 'all')).toContain('a \\* b \\<c\\> \\_d\\_');
  });
});
