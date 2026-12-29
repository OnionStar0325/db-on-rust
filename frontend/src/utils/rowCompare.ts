import { DataValue } from '../types';
import { rawOf, textOf, valuesEqual } from './dataValue';
import { jsonOf, stringifyExact } from './losslessJson';
import { toJsonValue } from './recordJson';

/** 비교할 레코드 하나 (그리드에서 선택한 행) */
export interface CompareRecord {
  /** 그리드에 보이는 행 번호 표시 (예: "#3", 추가 예정 행은 "+1") */
  label: string;
  values: DataValue[];
}

export interface CompareColumn {
  name: string;
  type: string;
}

/** 컬럼 하나의 비교 결과 */
export interface CompareLine {
  col: number;
  name: string;
  type: string;
  /** 모든 레코드의 값이 같은지 */
  equal: boolean;
  /** 레코드별 값이 기준(첫 번째 레코드)과 다른지 */
  differs: boolean[];
}

export interface Comparison {
  columns: CompareColumn[];
  records: CompareRecord[];
  lines: CompareLine[];
  diffCount: number;
}

const cell = (r: CompareRecord, col: number): DataValue => r.values[col] ?? { type: 'Null' };

export const compareRecords = (columns: CompareColumn[], records: CompareRecord[]): Comparison => {
  const lines = columns.map((c, col) => {
    const base = records[0] ? cell(records[0], col) : ({ type: 'Null' } as DataValue);
    const differs = records.map((r) => !valuesEqual(base, cell(r, col)));
    return { col, name: c.name, type: c.type, equal: !differs.some(Boolean), differs };
  });
  return { columns, records, lines, diffCount: lines.filter((l) => !l.equal).length };
};

/* ------------------------------------------------------------------ JSON */

/**
 * 비교 결과 JSON.
 * values 는 레코드 라벨 → 값 (숫자/불리언/JSON 은 타입 유지, NULL 은 null).
 */
export const toCompareJson = (cmp: Comparison, diffOnly: boolean): string => {
  const lines = diffOnly ? cmp.lines.filter((l) => !l.equal) : cmp.lines;
  return stringifyExact(
    {
      records: cmp.records.map((r) => r.label),
      columnCount: cmp.columns.length,
      differentColumns: cmp.lines.filter((l) => !l.equal).map((l) => l.name),
      columns: lines.map((l) => ({
        name: l.name,
        type: l.type,
        equal: l.equal,
        values: Object.fromEntries(cmp.records.map((r) => [r.label, jsonOf(cell(r, l.col))])),
      })),
    },
    2,
  );
};

/* ------------------------------------------------------------------ 레코드별 JSON View */

export interface JsonViewLine {
  text: string;
  /** 값이 다른 컬럼의 줄 */
  diff: boolean;
}

/**
 * 레코드마다 { 컬럼명: 값 } JSON 줄 목록을 만든다.
 * 레코드를 나란히 놓았을 때 같은 컬럼이 같은 높이에 오도록, 컬럼마다 가장 긴 레코드의 줄 수에 맞춰 빈 줄을 채운다.
 */
export const toRecordJsonViews = (cmp: Comparison, diffOnly: boolean): JsonViewLine[][] => {
  const lines = diffOnly ? cmp.lines.filter((l) => !l.equal) : cmp.lines;
  const views: JsonViewLine[][] = cmp.records.map(() => [{ text: '{', diff: false }]);
  lines.forEach((l, k) => {
    const comma = k < lines.length - 1 ? ',' : '';
    const bodies = cmp.records.map((r) => {
      const body = stringifyExact(toJsonValue(cell(r, l.col)), 2).split('\n');
      body[0] = `  ${JSON.stringify(l.name)}: ${body[0]}`;
      for (let i = 1; i < body.length; i++) body[i] = '  ' + body[i];
      body[body.length - 1] += comma;
      return body;
    });
    const height = Math.max(...bodies.map((b) => b.length));
    bodies.forEach((body, r) => {
      for (let i = 0; i < height; i++) views[r].push({ text: body[i] ?? '', diff: !l.equal });
    });
  });
  views.forEach((v) => v.push({ text: '}', diff: false }));
  return views;
};

/* ------------------------------------------------------------------ Markdown */

/** 표 칸 안에서 쓸 수 있게: 파이프 이스케이프(GFM 은 코드 안에서도 \| 를 | 로 읽는다), 줄바꿈은 <br> */
const mdCell = (s: string) => s.replace(/\|/g, '\\|').replace(/\r?\n/g, '<br>');

/** 인라인 코드: 값 안의 백틱 수보다 긴 백틱으로 감싼다 */
const mdCode = (s: string) => {
  if (s === '') return '` `';
  const longest = Math.max(0, ...(s.match(/`+/g) ?? []).map((m) => m.length));
  const fence = '`'.repeat(longest + 1);
  const pad = s.startsWith('`') || s.endsWith('`') ? ' ' : '';
  return `${fence}${pad}${s}${pad}${fence}`;
};

export interface MarkdownLabels {
  title: string;
  records: string;
  different: string;
  column: string;
  /** 차이가 없을 때 안내 */
  allEqual: string;
}

/**
 * 비교 결과 Markdown.
 * 컬럼마다 한 줄, 레코드마다 한 칸. 다른 컬럼은 첫 칸에 ≠, 기준 값과 기준과 다른 값은 굵게.
 */
export const toCompareMarkdown = (cmp: Comparison, diffOnly: boolean, labels: MarkdownLabels): string => {
  const lines = diffOnly ? cmp.lines.filter((l) => !l.equal) : cmp.lines;
  const out: string[] = [
    `# ${labels.title}`,
    '',
    `- ${labels.records}: ${cmp.records.map((r) => r.label).join(', ')}`,
    `- ${labels.different}: ${cmp.diffCount} / ${cmp.columns.length}`,
    '',
  ];
  if (lines.length === 0) {
    out.push(labels.allEqual, '');
    return out.join('\n');
  }
  out.push(`|  | ${labels.column} | ${cmp.records.map((r) => mdCell(r.label)).join(' | ')} |`);
  out.push(`|:-:|---|${cmp.records.map(() => '---').join('|')}|`);
  for (const l of lines) {
    const vals = cmp.records.map((r, i) => {
      const v = cell(r, l.col);
      const text = rawOf(v) === null ? '*NULL*' : mdCode(mdCell(textOf(v)));
      // 다른 컬럼은 기준(첫 번째 레코드) 값도 굵게
      return l.differs[i] || (i === 0 && !l.equal) ? `**${text}**` : text;
    });
    out.push(`| ${l.equal ? '' : '≠'} | ${mdCell(l.name)} | ${vals.join(' | ')} |`);
  }
  out.push('');
  return out.join('\n');
};
