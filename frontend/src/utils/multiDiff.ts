import type { ColumnMeta, DataValue, MultiDbRun, RowData } from '../types';
import { canonicalNumber } from './canonicalNumber';
import { rawOf, textOf } from './dataValue';

/**
 * 멀티 DB 결과의 차이 보기: 기준 DB 하나와 나머지를 키가 같은 행끼리 맞춰 비교한다.
 * 이미 받은 결과만 쓴다 (쿼리를 다시 실행하지 않는다).
 */

/** DB 마다 비교하는 최대 행 수. 넘는 행은 비교하지 않고 불완전한 비교로 알린다 */
export const DIFF_ROW_LIMIT = 50_000;
/** 목록에 만드는 최대 줄 수 (스크롤 영역 높이가 브라우저 한계를 넘지 않게) */
export const DIFF_LINE_LIMIT = 500_000;
/** 문제 있는 키를 DB 마다 보여 주는 최대 개수 */
export const BAD_KEY_SAMPLES = 20;

export interface CompareOptions {
  /** NULL 과 빈 문자열을 같게 본다 (Oracle 은 빈 문자열을 NULL 로 저장한다) */
  emptyAsNull: boolean;
  /** 문자열 끝 공백을 무시한다 (CHAR 채움) */
  trimTrailing: boolean;
  /** 날짜·시각의 초 아래 자릿수를 무시하고, 시각이 없는 날짜는 0시로 본다 */
  ignoreFraction: boolean;
}

/** 탭마다 보관하는 비교 설정. 컬럼은 이름이 아니라 columnIdsOf 의 ID 로 가리킨다 */
export interface MultiDiffOptions extends CompareOptions {
  /** 기준 DB 의 접속 ID (null = 비교할 수 있는 첫 번째 DB) */
  baseId: string | null;
  /** 직접 고른 키 컬럼 (null = PK 로 자동 선택) */
  keys: string[] | null;
  /** 비교에서 뺀 컬럼 */
  excluded: string[];
}

export const DEFAULT_DIFF_OPTIONS: MultiDiffOptions = {
  baseId: null,
  keys: null,
  excluded: [],
  emptyAsNull: false,
  trimTrailing: false,
  ignoreFraction: false,
};

/** 비교하는 DB 하나의 결과 */
export interface DiffSource {
  id: string;
  name: string;
  color: string;
  columns: ColumnMeta[];
  rows: RowData[];
  /** 컬럼 ID → 이 결과에서의 위치 */
  index: Map<string, number>;
  /** 받은 행 수 (비교 상한을 적용하기 전) */
  received: number;
  /** 비교하지 못한 행이 있다: 여기 없는 키를 누락으로 단정할 수 없다 */
  truncated: boolean;
}

export interface DiffColumn {
  id: string;
  /** 표시 이름 (기준 DB 의 표기. 같은 이름이 여러 번 나오면 번호를 붙인다) */
  name: string;
  /** 이 컬럼이 있는 DB 의 위치 (sources 기준) */
  inSources: number[];
}

/** 비교할 수 없는 DB: 실행 실패, 또는 조회 결과가 아님 */
export interface DiffExcludedSource {
  id: string;
  name: string;
  color: string;
  error: string | null;
}

export interface DiffInput {
  /** 비교하는 DB. 첫 번째가 기준 */
  sources: DiffSource[];
  excluded: DiffExcludedSource[];
  columns: DiffColumn[];
  /** 대소문자를 구분하는 이름 (caseSensitiveNames) */
  caseSensitive: ReadonlySet<string>;
}

/** 대소문자를 구분해야 하는 이름(소문자): 어느 한 결과 안에 id 와 ID 처럼 대소문자만 다른 컬럼이 함께 있다 */
export const caseSensitiveNames = (results: { columns: ColumnMeta[] }[]): Set<string> => {
  const names = new Set<string>();
  for (const { columns } of results) {
    const spelling = new Map<string, string>();
    for (const { name } of columns) {
      const lower = name.toLowerCase();
      const first = spelling.get(lower);
      if (first === undefined) spelling.set(lower, name);
      else if (first !== name) names.add(lower);
    }
  }
  return names;
};

/**
 * 컬럼 ID: '나온 순서:소문자 이름'. 한 결과에 같은 이름이 여러 번 나오면 나온 순서로 구분한다.
 * caseSensitive 에 든 이름은 '나온 순서=원래 이름' 이다. 구분 기호가 달라, 대소문자를 구분하지 않는 결과에서
 * 고른 id 가 id 와 ID 가 함께 있는 결과의 어느 한쪽으로 잘못 이어지지 않는다
 */
export const columnIdsOf = (columns: { name: string }[], caseSensitive?: ReadonlySet<string>): string[] => {
  const seen = new Map<string, number>();
  return columns.map((c) => {
    const lower = c.name.toLowerCase();
    const exact = !!caseSensitive?.has(lower);
    const name = exact ? c.name : lower;
    const n = seen.get(name) ?? 0;
    seen.set(name, n + 1);
    return `${n}${exact ? '=' : ':'}${name}`;
  });
};

/**
 * 결과마다의 컬럼 ID. 보통은 columnIdsOf 그대로다.
 * SELECT id, amt AS "ID" 를 Oracle 에 실행하면 두 컬럼이 모두 ID 로 온다. 이렇게 한 철자로만 되풀이된 이름이
 * 다른 결과에는 id 와 ID 로 나뉘어 있으면 이름으로는 맞출 수 없으므로 나온 순서대로 짝짓는다.
 * 나뉜 결과끼리 순서가 다르거나 개수가 맞지 않아 순서로도 정할 수 없으면 '순서#개수=이름' 으로 따로 둔다
 */
export const matchColumnIds = (results: { columns: { name: string }[] }[], caseSensitive: ReadonlySet<string>): string[][] => {
  const ids = results.map((r) => columnIdsOf(r.columns, caseSensitive));
  for (const lower of caseSensitive) {
    const groups = results.map((r) => r.columns.flatMap((c, i) => (c.name.toLowerCase() === lower ? [i] : [])));
    const isMixed = (r: number) => groups[r].some((i) => results[r].columns[i].name !== results[r].columns[groups[r][0]].name);
    const mixed = groups.flatMap((_g, r) => (isMixed(r) ? [groups[r].map((i) => ids[r][i])] : []));
    const order = mixed.every((m) => m.length === mixed[0].length && m.every((id, i) => id === mixed[0][i])) ? mixed[0] : null;
    groups.forEach((group, r) => {
      if (group.length < 2 || isMixed(r)) return;
      group.forEach((col, n) => {
        ids[r][col] = order?.length === group.length ? order[n] : `${n}#${group.length}=${results[r].columns[col].name}`;
      });
    });
  }
  return ids;
};

/** 컬럼 ID 의 이름 부분 */
export const nameOfId = (id: string): string => id.replace(/^\d+(#\d+)?[:=]/, '');

/** 대소문자를 구분하는 이름은 ID 의 철자로 보여 준다: 순서로 짝지은 Oracle 의 ID, ID 도 id, ID 로 구분된다 */
export const columnNameOf = (id: string, name: string): string => (/^\d+=/.test(id) ? nameOfId(id) : name);

/**
 * PK 이름 목록을 컬럼 ID 로 바꾼다. 비교하는 모든 DB 의 결과에 있지 않으면 null (직접 골라야 한다).
 * 대소문자를 구분하는 이름은 철자가 정확히 같은 컬럼만 고른다 (대소문자를 무시하면 어느 것인지 정할 수 없다).
 * 기준 DB 가 그 이름을 한 철자로 되풀이했으면 PK 가 그중 어느 것인지 알 수 없어 고르지 않는다
 */
export const autoKeys = (input: DiffInput, primaryKeys: string[]): string[] | null => {
  const repeatedInBase = (lower: string) => {
    const names = input.sources[0].columns.flatMap((c) => (c.name.toLowerCase() === lower ? [c.name] : []));
    return names.length > 1 && names.every((n) => n === names[0]);
  };
  if (primaryKeys.map((k) => k.toLowerCase()).some((k) => input.caseSensitive.has(k) && repeatedInBase(k))) return null;
  const ids = columnIdsOf(primaryKeys.map((name) => ({ name })), input.caseSensitive);
  return ids.length > 0 && usableKeys(input, ids) ? ids : null;
};

/** 키로 쓸 수 있는지: 비교하는 모든 DB 에 있는 컬럼이어야 한다 */
export const usableKeys = (input: DiffInput, ids: string[]): boolean =>
  ids.length > 0 && ids.every((id) => input.sources.every((s) => s.index.has(id)));

export const prepareDiff = (run: MultiDbRun, baseId: string | null, limit = DIFF_ROW_LIMIT): DiffInput => {
  const sources: DiffSource[] = [];
  const excluded: DiffExcludedSource[] = [];
  const compared = run.results.flatMap((r) => (r.success && r.data && r.data.columns.length > 0 ? [r.data] : []));
  const caseSensitive = caseSensitiveNames(compared);
  const columnIds = matchColumnIds(compared, caseSensitive);
  for (const r of run.results) {
    if (!r.success || !r.data || r.data.columns.length === 0) {
      excluded.push({ id: r.connectionId, name: r.connectionName, color: r.color, error: r.error });
      continue;
    }
    const { columns, rows } = r.data;
    const over = rows.length > limit;
    sources.push({
      id: r.connectionId,
      name: r.connectionName,
      color: r.color,
      columns,
      rows: over ? rows.slice(0, limit) : rows,
      index: new Map(columnIds[sources.length].map((id, i) => [id, i])),
      received: rows.length,
      truncated: over || !!r.truncated,
    });
  }
  const base = sources.findIndex((s) => s.id === baseId);
  if (base > 0) sources.unshift(...sources.splice(base, 1));

  const columns = new Map<string, DiffColumn>();
  sources.forEach((s, si) => {
    for (const [id, i] of s.index) {
      const known = columns.get(id);
      if (known) known.inSources.push(si);
      else {
        const occurrence = parseInt(id, 10);
        const name = columnNameOf(id, s.columns[i].name);
        // 짝짓지 못한 컬럼은 첫 번째부터 번호를 붙여 다른 DB 의 같은 이름과 구분한다
        const numbered = occurrence > 0 || /^\d+#/.test(id);
        columns.set(id, { id, name: numbered ? `${name} (${occurrence + 1})` : name, inSources: [si] });
      }
    }
  });
  return { sources, excluded, columns: [...columns.values()], caseSensitive };
};

/* ------------------------------------------------------------------ 값 비교 */

type ColumnKind = 'number' | 'time' | 'other';

const kindOfColumn = (c: ColumnMeta): ColumnKind =>
  c.data_type === 'Integer' || c.data_type === 'Float'
    ? 'number'
    : c.data_type === 'DateTime' || c.data_type === 'Date' || c.data_type === 'Time'
      ? 'time'
      : 'other';

const DATE_ONLY = /^\d{4}-\d{2}-\d{2}$/;
const withoutFraction = (s: string): string =>
  DATE_ONLY.test(s) ? `${s} 00:00:00` : s.replace(/^(\d{4}-\d{2}-\d{2})T/, '$1 ').replace(/(\d{2}:\d{2}:\d{2})\.\d+/, '$1');

/**
 * 비교용 문자열. 같은 값이면 같은 문자열이 된다. NULL 은 null.
 * 숫자(숫자 값, 또는 자릿수가 길어 문자열로 온 숫자 컬럼의 값)는 십진수 표기를 맞춘다.
 */
const comparable = (v: DataValue | undefined, kind: ColumnKind, o: CompareOptions): string | null => {
  if (!v || rawOf(v) === null) return null;
  let s = textOf(v);
  if (v.type === 'Int' || v.type === 'Float' || (v.type === 'Text' && kind === 'number')) return canonicalNumber(s) ?? s;
  if (o.ignoreFraction && (v.type === 'DateTime' || kind === 'time')) s = withoutFraction(s);
  if (v.type === 'Text') {
    if (o.trimTrailing) s = s.replace(/ +$/, '');
    if (o.emptyAsNull && s === '') return null;
  }
  return s;
};

/** 키는 NULL 과 빈 문자열을 늘 구분한다 (옵션 때문에 빈 문자열 키가 NULL 키로 막히지 않도록) */
const keyOptions = (o: CompareOptions): CompareOptions => ({ ...o, emptyAsNull: false });

/* ------------------------------------------------------------------ 행 맞추기 */

/** same: 같음, diff: 값 다름, missing: 기준에만 있음, extra: 기준에 없음, unknown: 결과가 잘려 있는지 알 수 없음, none: 이 DB 와 상관없는 행 */
export type DiffStatus = 'same' | 'diff' | 'missing' | 'extra' | 'unknown';

export interface DiffRow {
  /** 키 표시 값 (키 컬럼 순서) */
  key: string[];
  /** DB 별 행 위치 (없으면 -1) */
  at: number[];
  /** DB 별 상태. 기준과, 양쪽 모두 없는 DB 는 null */
  status: (DiffStatus | null)[];
  /** DB 별로 기준과 값이 다른 컬럼 (columns 의 위치) */
  diffs: (number[] | null)[];
}

export interface BadKeySample {
  /** 키 표시 값. NULL 은 null */
  key: (string | null)[];
  /** 같은 키의 행 수 */
  count: number;
}

/** 키로 행을 맞출 수 없는 DB */
export interface BadKeys {
  source: number;
  duplicates: BadKeySample[];
  duplicateTotal: number;
  nulls: BadKeySample[];
  nullTotal: number;
}

export type DiffResult = { ok: true; rows: DiffRow[] } | { ok: false; bad: BadKeys[] };

interface KeyIndex {
  /** 비교용 키 → 행 위치 */
  rows: Map<string, number>;
  bad: Omit<BadKeys, 'source'> | null;
}

const indexKeys = (s: DiffSource, keys: string[], o: CompareOptions): KeyIndex => {
  const cols = keys.map((id) => s.index.get(id)!);
  const kinds = cols.map((c) => kindOfColumn(s.columns[c]));
  const rows = new Map<string, number>();
  const repeated = new Map<string, { row: number; count: number }>();
  const nulls: BadKeySample[] = [];
  let nullTotal = 0;
  const shown = (row: number) => cols.map((c) => (rawOf(s.rows[row].values[c]) === null ? null : textOf(s.rows[row].values[c])));
  for (let r = 0; r < s.rows.length; r++) {
    let key = '';
    let isNull = false;
    for (let k = 0; k < cols.length; k++) {
      const part = comparable(s.rows[r].values[cols[k]], kinds[k], o);
      if (part === null) {
        isNull = true;
        break;
      }
      // 복합 키는 길이를 함께 적어 ('a', 'bc') 와 ('ab', 'c') 를 구분한다
      key = cols.length === 1 ? part : `${key}${part.length}:${part}`;
    }
    if (isNull) {
      nullTotal++;
      if (nulls.length < BAD_KEY_SAMPLES) nulls.push({ key: shown(r), count: 1 });
      continue;
    }
    if (!rows.has(key)) rows.set(key, r);
    else {
      const dup = repeated.get(key);
      if (dup) dup.count++;
      else repeated.set(key, { row: r, count: 2 });
    }
  }
  if (repeated.size === 0 && nullTotal === 0) return { rows, bad: null };
  const duplicates = [...repeated.values()].slice(0, BAD_KEY_SAMPLES).map((d) => ({ key: shown(d.row), count: d.count }));
  return { rows, bad: { duplicates, duplicateTotal: repeated.size, nulls, nullTotal } };
};

/** 키가 같은 행끼리 맞춰 기준과 나머지를 비교한다. 키가 중복되거나 NULL 이면 비교하지 않고 그 키를 돌려준다 */
export const compareSources = (input: DiffInput, keys: string[], excluded: string[], o: CompareOptions): DiffResult => {
  const { sources, columns } = input;
  const indexes = sources.map((s) => indexKeys(s, keys, keyOptions(o)));
  const bad = indexes.flatMap((x, source) => (x.bad ? [{ source, ...x.bad }] : []));
  if (bad.length > 0) return { ok: false, bad };

  const skip = new Set([...excluded, ...keys]);
  // 대상마다: 기준과 양쪽에 다 있는 컬럼만 비교한다
  const pairs = sources.map((s, si) =>
    si === 0
      ? []
      : columns.flatMap((c, col) => {
          const a = sources[0].index.get(c.id);
          const b = s.index.get(c.id);
          if (a === undefined || b === undefined || skip.has(c.id)) return [];
          return [{ col, a, b, kindA: kindOfColumn(sources[0].columns[a]), kindB: kindOfColumn(s.columns[b]) }];
        }),
  );
  const diffOf = (si: number, baseRow: number, row: number): number[] | null => {
    const x = sources[0].rows[baseRow].values;
    const y = sources[si].rows[row].values;
    let out: number[] | null = null;
    for (const p of pairs[si]) {
      const a = x[p.a];
      const b = y[p.b];
      // 대부분의 값은 그대로 같다: 표기를 맞추기 전에 먼저 거른다
      if (a && b && a.type === b.type && a.exact === b.exact && a.value === b.value) continue;
      if (comparable(a, p.kindA, o) !== comparable(b, p.kindB, o)) (out ??= []).push(p.col);
    }
    return out;
  };

  const rows: DiffRow[] = [];
  const add = (key: string, owner: number, ownerRow: number) => {
    const at = indexes.map((x) => x.rows.get(key) ?? -1);
    const row: DiffRow = {
      key: keys.map((id) => textOf(sources[owner].rows[ownerRow].values[sources[owner].index.get(id)!])),
      at,
      status: sources.map(() => null),
      diffs: sources.map(() => null),
    };
    for (let si = 1; si < sources.length; si++) {
      if (at[0] >= 0 && at[si] >= 0) {
        row.diffs[si] = diffOf(si, at[0], at[si]);
        row.status[si] = row.diffs[si] ? 'diff' : 'same';
      } else if (at[0] >= 0) row.status[si] = sources[si].truncated ? 'unknown' : 'missing';
      else if (at[si] >= 0) row.status[si] = sources[0].truncated ? 'unknown' : 'extra';
    }
    rows.push(row);
  };
  for (const [key, r] of indexes[0].rows) add(key, 0, r);
  // 기준에 없는 키: 처음 나온 DB 의 순서로 뒤에 붙인다
  for (let si = 1; si < sources.length; si++) {
    for (const [key, r] of indexes[si].rows) {
      if (indexes.slice(0, si).some((x) => x.rows.has(key))) continue;
      add(key, si, r);
    }
  }
  return { ok: true, rows };
};

/* ------------------------------------------------------------------ 목록 */

export type DiffCounts = Record<DiffStatus, number>;

/** 고른 DB 에서 이 행의 상태들. 상관있는 DB 가 모두 같을 때만 같음이다 */
const statusesOf = (row: DiffRow, targets: number[]): Set<DiffStatus> => {
  const set = new Set<DiffStatus>();
  for (const si of targets) {
    const s = row.status[si];
    if (s) set.add(s);
  }
  if (set.size > 1) set.delete('same');
  return set;
};

/** 상태별 행 수. DB 마다 상태가 다른 행은 상태마다 한 번씩 센다 */
export const countRows = (rows: DiffRow[], targets: number[]): DiffCounts => {
  const counts: DiffCounts = { diff: 0, missing: 0, extra: 0, unknown: 0, same: 0 };
  for (const row of rows) for (const s of statusesOf(row, targets)) counts[s]++;
  return counts;
};

/** 목록 한 줄. 값 다름은 컬럼마다 한 줄, 나머지 상태는 행마다 한 줄 (col = -1) */
export interface DiffLine {
  row: DiffRow;
  status: DiffStatus;
  col: number;
}

export interface LineFilter {
  statuses: ReadonlySet<DiffStatus>;
  /** 비교 대상 DB 의 위치 (기준 제외) */
  targets: number[];
  /** 이 컬럼의 값 차이만 (null = 모든 컬럼) */
  column: number | null;
  /** 키·컬럼 이름·값에 이 글자가 있는 줄만 */
  text?: string;
}

export type CellState = 'value' | 'present' | 'absent' | 'unknown' | 'noColumn';

/** 목록 칸 하나: 값 다름 줄은 값, 나머지 줄은 행이 있는지 */
export const lineCell = (input: DiffInput, line: DiffLine, si: number): { state: CellState; value?: DataValue; differs: boolean } => {
  const { row, col } = line;
  const s = input.sources[si];
  if (row.at[si] < 0) return { state: s.truncated ? 'unknown' : 'absent', differs: false };
  if (col < 0) return { state: 'present', differs: false };
  const i = s.index.get(input.columns[col].id);
  if (i === undefined) return { state: 'noColumn', differs: false };
  return { state: 'value', value: s.rows[row.at[si]].values[i] ?? { type: 'Null' }, differs: !!row.diffs[si]?.includes(col) };
};

const LINE_ORDER: DiffStatus[] = ['missing', 'extra', 'unknown', 'same'];

export const buildLines = (input: DiffInput, rows: DiffRow[], f: LineFilter, limit = DIFF_LINE_LIMIT): { lines: DiffLine[]; capped: boolean } => {
  const lines: DiffLine[] = [];
  const needle = f.text?.trim().toLowerCase() ?? '';
  const shown = [0, ...f.targets];
  const matches = (line: DiffLine) =>
    needle === '' ||
    line.row.key.some((k) => k.toLowerCase().includes(needle)) ||
    (line.col >= 0 &&
      (input.columns[line.col].name.toLowerCase().includes(needle) ||
        shown.some((si) => {
          const { value } = lineCell(input, line, si);
          return !!value && textOf(value).toLowerCase().includes(needle);
        })));
  for (const row of rows) {
    const statuses = statusesOf(row, f.targets);
    const found: DiffLine[] = [];
    if (statuses.has('diff') && f.statuses.has('diff')) {
      const cols = new Set<number>();
      for (const si of f.targets) for (const c of row.diffs[si] ?? []) if (f.column === null || f.column === c) cols.add(c);
      for (const col of [...cols].sort((a, b) => a - b)) found.push({ row, status: 'diff', col });
    }
    // 컬럼을 고르면 그 컬럼의 값 차이만 본다 (행 단위 상태에는 컬럼이 없다)
    if (f.column === null) {
      for (const status of LINE_ORDER) if (statuses.has(status) && f.statuses.has(status)) found.push({ row, status, col: -1 });
    }
    for (const line of found) {
      if (!matches(line)) continue;
      if (lines.length >= limit) return { lines, capped: true };
      lines.push(line);
    }
  }
  return { lines, capped: false };
};

/* ------------------------------------------------------------------ 복사 */

const tsvField = (s: string) => (/[\t\r\n"]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);

export interface DiffTsvLabels {
  status: string;
  key: string;
  column: string;
  statuses: Record<DiffStatus, string>;
  states: Record<Exclude<CellState, 'value'>, string>;
}

/** 키 표시: 복합 키는 쉼표로 잇는다 */
export const keyText = (key: (string | null)[]): string => key.map((k) => k ?? 'NULL').join(', ');

/** 차이 목록을 탭 구분 텍스트로 (Excel 붙여넣기 형식). NULL 은 빈 문자열과 구분되게 NULL 로 적는다 */
export const linesToTsv = (input: DiffInput, lines: DiffLine[], targets: number[], labels: DiffTsvLabels): string => {
  const shown = [0, ...targets];
  const head = [labels.status, labels.key, labels.column, ...shown.map((si) => input.sources[si].name)];
  const body = lines.map((line) => [
    labels.statuses[line.status],
    keyText(line.row.key),
    line.col >= 0 ? input.columns[line.col].name : '',
    ...shown.map((si) => {
      const c = lineCell(input, line, si);
      if (c.state !== 'value') return labels.states[c.state];
      return rawOf(c.value!) === null ? 'NULL' : textOf(c.value!);
    }),
  ]);
  return [head, ...body].map((r) => r.map(tsvField).join('\t')).join('\r\n');
};
