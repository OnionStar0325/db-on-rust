import { DataValue } from '../types';
import { textOf } from './dataValue';
import { jsonOf, stringifyExact } from './losslessJson';
import { postJson } from './api';
import { trackWork } from './activeWork';

export type ExportFormat = 'csv' | 'tsv' | 'json' | 'md' | 'xlsx';

/** 내보낼 표 데이터 (그리드의 필터/정렬이 반영된 행 순서) */
export interface ExportTable {
  columns: string[];
  rows: DataValue[][];
  /** 컬럼의 DB 형식 이름 (SQL 문 생성의 리터럴 형식) */
  types?: string[];
  /** 드라이버가 키로 표시한 컬럼 */
  keys?: boolean[];
}

const csvField = (s: string) => (/[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);

/** CSV: 첫 줄 컬럼명, NULL 은 빈 칸. Excel 이 UTF-8 로 열도록 BOM 을 붙인다. */
export const toCsv = ({ columns, rows }: ExportTable): string =>
  '﻿' +
  [columns.map(csvField).join(','), ...rows.map((r) => r.map((v) => csvField(textOf(v))).join(','))].join('\r\n') +
  '\r\n';

const tsvField = (s: string) => (/[\t\r\n"]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);

/** TSV: 탭 구분 (Excel 붙여넣기 형식). 첫 줄 컬럼명, NULL 은 빈 칸 */
export const toTsv = ({ columns, rows }: ExportTable): string =>
  [columns.map(tsvField).join('\t'), ...rows.map((r) => r.map((v) => tsvField(textOf(v))).join('\t'))].join('\r\n') + '\r\n';

const mdField = (s: string) => s.replace(/\\/g, '\\\\').replace(/\|/g, '\\|').replace(/\r?\n/g, '<br>');

/** Markdown 표. NULL 은 빈 칸 */
export const toMarkdown = ({ columns, rows }: ExportTable): string =>
  [
    `| ${columns.map(mdField).join(' | ')} |`,
    `| ${columns.map(() => '---').join(' | ')} |`,
    ...rows.map((r) => `| ${r.map((v) => mdField(textOf(v))).join(' | ')} |`),
  ].join('\n') + '\n';

/** JSON: 행마다 { 컬럼명: 값 } 객체의 배열. 숫자/불리언/JSON 값은 타입을 유지하고 NULL 은 null. 큰 숫자도 자릿수 그대로 숫자로 쓴다. */
export const toJson = ({ columns, rows }: ExportTable): string =>
  stringifyExact(
    rows.map((r) => Object.fromEntries(columns.map((c, i) => [c, r[i] ? jsonOf(r[i]) : null]))),
    2,
  );

let desktopFlag: Promise<boolean> | null = null;
/** 데스크톱 앱인지 (서버 저장소 정보로 판별, 한 번만 조회) */
const isDesktop = (): Promise<boolean> => {
  desktopFlag ??= fetch('/api/storage/info')
    .then((r) => (r.ok ? r.json() : null))
    .then((info: { desktop?: boolean } | null) => !!info?.desktop)
    .catch(() => false);
  return desktopFlag;
};

/**
 * 파일로 저장. 데스크톱은 서버가 다운로드 폴더에 직접 쓰고 그 경로를 돌려준다
 * (웹뷰의 파일 다운로드에 의존하지 않음). 웹은 브라우저 다운로드를 쓰고 null 을 돌려준다.
 */
export const saveExport = (name: string, format: ExportFormat, table: ExportTable): Promise<string | null> =>
  format === 'xlsx' ? trackWork({ kind: 'export', name: `${name}.xlsx` }, saveXlsx(name, table)) : saveTextFile(
    name,
    format,
    format === 'csv' ? toCsv(table) : format === 'tsv' ? toTsv(table) : format === 'md' ? toMarkdown(table) : toJson(table),
  );

/**
 * Excel(.xlsx): 서버가 만든다 (숫자·불리언은 그 형식, 나머지는 글자, NULL 은 빈 칸).
 * 데스크톱은 서버가 다운로드 폴더에 저장하고 경로를 돌려주고, 웹은 받은 파일을 브라우저로 내려받는다
 */
const saveXlsx = async (name: string, table: ExportTable): Promise<string | null> => {
  const res = await postJson('/api/export/xlsx', { name, columns: table.columns, rows: table.rows });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  if ((res.headers.get('content-type') ?? '').includes('application/json')) return ((await res.json()) as { path: string }).path;
  const blob = await res.blob();
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = /filename="([^"]+)"/.exec(res.headers.get('content-disposition') ?? '')?.[1] ?? `${name || 'result'}.xlsx`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  return null;
};

const MIME: Record<SaveExt, string> = {
  csv: 'text/csv;charset=utf-8',
  tsv: 'text/tab-separated-values;charset=utf-8',
  json: 'application/json',
  md: 'text/markdown;charset=utf-8',
  sql: 'application/sql;charset=utf-8',
};

export type SaveExt = Exclude<ExportFormat, 'xlsx'> | 'sql';

/** 텍스트 파일 저장. 저장 위치 규칙은 saveExport 와 같다 */
export const saveTextFile = (name: string, format: SaveExt, content: string): Promise<string | null> =>
  trackWork({ kind: 'export', name: `${name}.${format}` }, writeTextFile(name, format, content));

const writeTextFile = async (name: string, format: SaveExt, content: string): Promise<string | null> => {
  if (await isDesktop()) {
    const res = await postJson('/api/export/save-file', { name, ext: format, content });
    if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
    return ((await res.json()) as { path: string }).path;
  }
  const blob = new Blob([content], { type: MIME[format] });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  // 서버(데스크톱) 저장과 같은 형식의 로컬 시각: YYYYMMDD-HHMMSS
  const d = new Date();
  const p2 = (n: number) => String(n).padStart(2, '0');
  const stamp = `${d.getFullYear()}${p2(d.getMonth() + 1)}${p2(d.getDate())}-${p2(d.getHours())}${p2(d.getMinutes())}${p2(d.getSeconds())}`;
  a.download = `${name.replace(/[^\p{L}\p{N}_-]+/gu, '_') || 'result'}-${stamp}.${format}`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  return null;
};
