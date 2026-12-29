import { describe, expect, it } from 'vitest';
import { compareCells, matchesFilter } from '../components/grid/model';
import type { ColumnMeta, DatabaseKind, DataValue, QueryResult, RowDiff } from '../types';
import { parseEdited, textOf, valuesEqual } from './dataValue';
import { toCsv, toJson, toMarkdown, toTsv } from './exportResult';
import { editCell, jsonOf, parseExactJson, parseResultResponse, restoreTextCells, stringifyExact, stringifyRequest } from './losslessJson';
import { recordToJsonLines, makeMatcher } from './recordJson';
import { compareRecords, toCompareJson, toCompareMarkdown, toRecordJsonViews } from './rowCompare';
import { generateDml } from './sqlGenerate';
import { toSqlInList } from './sqlInList';

const I64 = ['9007199254740991', '9007199254740992', '9007199254740993', '-9007199254740993', '-9223372036854775808', '9223372036854775807'];
const U64_MAX = '18446744073709551615';
const DECIMAL = '-1234567890123456789012345678.0123456789';
/** 서버는 64비트를 넘는 정수와 긴 소수를 글자로 보낸다 */
const wire = (v: string | null) =>
  v === null ? '{"type":"Null"}' : I64.includes(v) || v.length < 10 ? `{"type":"Int","value":${v}}` : `{"type":"Text","value":"${v}"}`;
const ALL = [...I64, U64_MAX, DECIMAL, '7', null];

const col = (name: string, data_type: string): ColumnMeta => ({ name, data_type, raw_type_name: data_type, is_nullable: true, is_primary_key: false });
const load = (cells: string[], type = 'Float'): DataValue[] => {
  const rows = cells.map((c) => `{"values":[${c}]}`).join();
  const body = `{"outcomes":[{"data":{"columns":[${JSON.stringify(col('n', type))}],"rows":[${rows}]}}]}`;
  return parseResultResponse<{ outcomes: { data: QueryResult }[] }>(body).outcomes[0].data.rows.map((r) => r.values[0]);
};
const cells = load(ALL.map(wire));
const texts = ALL.map((v) => v ?? '');

describe('big numbers from the server', () => {
  it('are shown exactly', () => expect(cells.map(textOf)).toEqual(texts));

  it('are also exact in later chunks', () => {
    const chunk = parseResultResponse<{ rows: { values: DataValue[] }[]; done: boolean }>(
      `{"rows":[${ALL.map((v) => `{"values":[${wire(v)}]}`).join()}],"done":false,"error":null}`,
    );
    restoreTextCells([col('n', 'Integer')], chunk.rows);
    expect(chunk.rows.map((r) => r.values[0])).toEqual(cells);
    expect(chunk.done).toBe(false);
  });

  it('go back to the server as they came', () => {
    const body = stringifyRequest({ diffs: cells, note: 'say "exact":"1"' });
    expect(body).toBe(`{"diffs":[${ALL.map(wire).join()}],"note":"say \\"exact\\":\\"1\\""}`);
  });

  it('leave text columns and other text in number columns alone', () => {
    expect(load([wire(U64_MAX), '{"type":"Text","value":"007"}'], 'Text')).toEqual([{ type: 'Text', value: U64_MAX }, { type: 'Text', value: '007' }]);
    expect(load(['{"type":"Text","value":"NaN"}', '{"type":"Text","value":"$1,000.00"}'])).toEqual([{ type: 'Text', value: 'NaN' }, { type: 'Text', value: '$1,000.00' }]);
  });

  it('are the same with and without a JSON cell in the result, and text that looks like a cell is not touched', () => {
    const text = '{"type":"Int","value":9007199254740993}';
    const plain = [...ALL.map(wire), JSON.stringify({ type: 'Text', value: text })];
    expect(load(plain, 'Json').at(-1)).toMatchObject({ exact: text });
    expect(load(plain, 'Text').at(-1)).toEqual({ type: 'Text', value: text });
    expect(load([...plain, '{"type":"Json","value":{"a":1}}'], 'Text').slice(0, -1)).toEqual(load(plain, 'Text'));
  });

  it('small values are read and sent as before', () => {
    const small: DataValue[] = [{ type: 'Int', value: 7 }, { type: 'Float', value: 0.1 }, { type: 'Text', value: '9007199254740993' }, { type: 'Null' }];
    expect(load(small.map((c) => JSON.stringify(c)))).toEqual([...small.slice(0, 2), { type: 'Int', value: 9007199254740992, exact: '9007199254740993' }, small[3]]);
    expect(stringifyRequest({ rows: small })).toBe(JSON.stringify({ rows: small }));
  });
});

describe('typed and pasted numbers', () => {
  const sent = (input: string, original: DataValue) => stringifyRequest(parseEdited(input, original));

  it('keep every digit whatever the cell held before', () => {
    for (const original of [{ type: 'Int', value: 1 }, { type: 'Float', value: 1.5 }, { type: 'Null' }, cells[2], cells[7]] as DataValue[]) {
      for (const v of [...I64.filter((x) => !Number.isSafeInteger(Number(x))), U64_MAX, DECIMAL]) {
        expect(textOf(parseEdited(v, original))).toBe(v);
        if (original.type !== 'Float') expect(sent(v, original)).toBe(wire(v));
      }
    }
    expect(sent('9007199254740995', { type: 'Float', value: 1.5 })).toBe('{"type":"Int","value":9007199254740995}');
    expect(sent('10000000000000000000', { type: 'Int', value: 1 })).toBe('{"type":"Text","value":"10000000000000000000"}');
  });

  it('small input gives the same cell as before', () => {
    expect(parseEdited('9007199254740991', { type: 'Int', value: 1 })).toEqual({ type: 'Int', value: 9007199254740991 });
    expect(parseEdited(' 1e3 ', { type: 'Int', value: 1 })).toEqual({ type: 'Int', value: 1000 });
    expect(parseEdited('0x10', { type: 'Int', value: 1 })).toEqual({ type: 'Int', value: 16 });
    expect(parseEdited('12', { type: 'Float', value: 1 })).toEqual({ type: 'Float', value: 12 });
    expect(parseEdited('0.30000000000000004', { type: 'Float', value: 1 })).toEqual({ type: 'Float', value: 0.30000000000000004 });
  });

  it('confirming a cell without a change is not an edit', () => {
    const [padded] = load(['{"type":"Text","value":"12345.50000000000000"}']);
    for (const c of [...cells, padded]) expect(valuesEqual(parseEdited(textOf(c), c), c)).toBe(true);
  });
});

describe('sort and filter', () => {
  it('tell neighbours apart and follow the real order', () => {
    const sorted = [...cells].sort((a, b) => compareCells(a, b, 'asc')).map(textOf);
    expect(sorted).toEqual([DECIMAL, '-9223372036854775808', '-9007199254740993', '7', '9007199254740991', '9007199254740992', '9007199254740993', '9223372036854775807', U64_MAX, '']);
    const decimals = load(['10.12345678901234567891', '9.5000000000000000000', '10.1234567890123456789'].map((v) => `{"type":"Text","value":"${v}"}`));
    expect([...decimals].sort((a, b) => compareCells(a, b, 'desc')).map(textOf)).toEqual(['10.12345678901234567891', '10.1234567890123456789', '9.5000000000000000000']);
  });

  it('filters match only the exact value', () => {
    const hits = (op: 'equals' | 'gt' | 'lte', value: string) => cells.filter((c) => matchesFilter(c, { op, value })).map(textOf);
    expect(hits('equals', '9007199254740993')).toEqual(['9007199254740993']);
    expect(hits('equals', '9007199254740993.0')).toEqual(['9007199254740993']);
    expect(hits('gt', '9223372036854775806')).toEqual(['9223372036854775807', U64_MAX]);
    expect(hits('lte', '-9223372036854775807')).toEqual(['-9223372036854775808', DECIMAL]);
  });
});

describe('everything written from the grid', () => {
  const table = { columns: ['n'], rows: cells.map((c) => [c]) };

  it('exports exact numbers in every text format', () => {
    expect(toCsv(table)).toBe('\uFEFF' + ['n', ...texts].join('\r\n') + '\r\n');
    expect(toTsv(table)).toBe(['n', ...texts].join('\r\n') + '\r\n');
    for (const v of texts.filter(Boolean)) expect(toMarkdown(table)).toContain(`| ${v} |`);
    expect(toJson(table)).toBe(`[\n${ALL.map((v) => `  {\n    "n": ${v}\n  }`).join(',\n')}\n]`);
  });

  it('writes exact keys and values in SQL', () => {
    const target = { kind: 'mysql' as const, table: 't', schema: null, columns: [{ name: 'id' }, { name: 'v' }], keyCols: [0] };
    const row = [cells[6], cells[2]];
    expect(generateDml('insert', target, [row], [0, 1])).toBe(`INSERT INTO \`t\` (\`id\`, \`v\`) VALUES (${U64_MAX}, 9007199254740993);`);
    expect(generateDml('update', target, [row], [0, 1])).toBe(`UPDATE \`t\` SET \`v\` = 9007199254740993 WHERE \`id\` = ${U64_MAX};`);
    for (const kind of ['mysql', 'oracle', 'mssql', 'postgres', 'sqlite'] as const) {
      expect(generateDml('merge', { ...target, kind }, [row], [0, 1])).toContain(U64_MAX);
    }
    // 이웃한 값은 서로 다른 값이다 (중복 제거에서 합쳐지지 않는다)
    expect(toSqlInList(cells.map((c) => [c]), 'postgres')).toBe(ALL.map((v) => v ?? 'NULL').join(', '));
  });

  it('builds grid changes with exact keys', () => {
    const diff: RowDiff = { table_name: 't', action: 'Update', primary_keys: { id: cells[2] }, changed_cells: [{ column_name: 'v', original_value: cells[3], new_value: cells[5] }], insert_values: {} };
    const body = stringifyRequest({ diffs: [diff] });
    for (const i of [2, 3, 5]) expect(body).toContain(`{"type":"Int","value":${ALL[i]}}`);
    expect(body).not.toContain('exact');
  });

  it('compares rows by the exact value', () => {
    const cmp = compareRecords([{ name: 'n', type: '' }], [1, 2].map((i) => ({ label: `#${i}`, values: [cells[i]] })));
    expect(cmp.diffCount).toBe(1);
    expect(toCompareJson(cmp, false)).toContain('"#2": 9007199254740993');
    expect(toRecordJsonViews(cmp, false)[1][1].text).toBe('  "n": 9007199254740993');
    expect(toCompareMarkdown(cmp, false, { title: '', records: '', different: '', column: '', allEqual: '' })).toContain('9007199254740993');
  });
});

describe('numbers inside JSON', () => {
  const raw = '{"id":9007199254740993,"list":[18446744073709551616,0.12345678901234567890],"s":"9007199254740993","n":1.5}';
  const pretty = '  "doc": {\n    "id": 9007199254740993,\n    "list": [\n      18446744073709551616,\n      0.12345678901234567890\n    ],\n    "s": "9007199254740993",\n    "n": 1.5\n  }';
  const view = (value: DataValue, find = '') => recordToJsonLines([{ name: 'doc', value }], '', makeMatcher(find).matcher).map((l) => l.text).join('\n');
  const text = `{"type":"Text","value":${JSON.stringify(raw)}}`;

  it('are shown as stored, from a JSON column or a text column', () => {
    for (const type of ['Json', 'Text']) expect(view(load([text], type)[0])).toBe(`{\n${pretty}\n}`);
    expect(view(load(['{"type":"Json","value":{"id":9007199254740993}}'], 'Json')[0])).toBe('{\n  "doc": {\n    "id": 9007199254740993\n  }\n}');
    expect(view(load([text], 'Json')[0], '740993')).toContain('"id": 9007199254740993');
    expect(view(load([text], 'Json')[0], '551616')).toContain('18446744073709551616');
  });

  it('survive an edit and an export of the JSON value', () => {
    const [cell] = load([text], 'Json');
    expect(cell.type).toBe('Json');
    expect(stringifyRequest(cell)).toBe(text);
    const edited = raw.replace('740993', '740995');
    expect(stringifyRequest(parseEdited(edited, cell))).toBe(`{"type":"Text","value":${JSON.stringify(edited)}}`);
    expect(stringifyRequest(parseEdited('{"a": 1}', cell))).toBe('{"type":"Json","value":{"a":1}}');
    expect(toJson({ columns: ['doc'], rows: [[cell]] })).toContain('"id": 9007199254740993');
    expect(stringifyExact(parseExactJson(raw))).toBe(raw);
  });
});

describe('MySQL BIT values above the signed 64-bit range', () => {
  const column = (raw_type_name: string): ColumnMeta => ({ name: 'b', data_type: 'Integer', raw_type_name, is_nullable: true, is_primary_key: false });
  const max = '18446744073709551615';
  const cell = parseEdited(max, { type: 'Int', value: 0 });

  it('are sent as an unsigned number, never as quoted text', () => {
    expect(stringifyRequest({ v: editCell(cell, column('BIT'), 'mysql') })).toBe(`{"v":{"type":"UInt","value":${max}}}`);
    // 같은 요청에 exact 를 지닌 다른 셀이 있어도 같다
    expect(stringifyRequest([editCell(cell, column('BIT'), 'mysql'), cell])).toBe(`[{"type":"UInt","value":${max}},{"type":"Text","value":"${max}"}]`);
  });

  it('leaves every other column and value as it was', () => {
    expect(editCell(cell, column('LONGLONG'), 'mysql')).toBe(cell);
    expect(editCell(cell, column('BIT'), 'postgres')).toBe(cell);
    for (const s of ['5', '9223372036854775807', '18446744073709551616', '-9223372036854775809', '1.5']) {
      const c = parseEdited(s, { type: 'Int', value: 0 });
      expect(editCell(c, column('BIT'), 'mysql')).toBe(c);
    }
  });
});

describe('floating-point cells in grid changes', () => {
  const column = (raw_type_name: string): ColumnMeta => ({ name: 'c', data_type: 'Float', raw_type_name, is_nullable: true, is_primary_key: false });
  const send = (value: number, type: string, kind: DatabaseKind, key: boolean) => stringifyRequest(editCell({ type: 'Float', value }, column(type), kind, key));

  it('MySQL FLOAT keys are sent as the double MySQL compares', () => {
    expect(send(0.1, 'FLOAT', 'mysql', true)).toBe('{"type":"Float","value":0.10000000149011612}');
    expect(send(0.1, 'FLOAT', 'mysql', false)).toBe('{"type":"Float","value":0.1}');
    expect(send(3.4028235e38, 'FLOAT', 'mysql', false)).toBe('{"type":"Float","value":3.4028234663852886e+38}');
    expect(send(1e300, 'FLOAT', 'mysql', false)).toBe('{"type":"Float","value":1e+300}');
    expect(send(0.1, 'DOUBLE', 'mysql', true)).toBe('{"type":"Float","value":0.1}');
    expect(send(0.1, 'FLOAT', 'sqlite', true)).toBe('{"type":"Float","value":0.1}');
  });

  it('negative zero keeps its sign', () => {
    expect(send(-0, 'DOUBLE', 'mysql', false)).toBe('{"type":"Float","value":-0.0}');
    expect(stringifyExact(jsonOf({ type: 'Float', value: -0 }))).toBe('-0.0');
  });
});
