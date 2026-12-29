/**
 * 실행 계획(Explain) 결과를 DB 와 상관없는 트리로 바꾼다 (결과 패널의 "플랜 트리" 탭).
 *
 * DB 마다 출력 모양이 다르다:
 *  - SQLite  EXPLAIN QUERY PLAN: id / parent / notused / detail 행. parent 로 트리를 만든다
 *  - PostgreSQL EXPLAIN, MySQL EXPLAIN FORMAT=TREE: 한 컬럼의 텍스트. "->" 의 들여쓰기가 단계다
 *  - MySQL/MariaDB EXPLAIN: 표 (id, select_type, table, type, key, rows, Extra ...). id 별로 묶는다
 *  - Oracle DBMS_XPLAN.DISPLAY: "| Id | Operation | Name | ..." 텍스트 표. Operation 의 앞 공백이 단계다
 * 알아보지 못한 모양이면 null (원본 출력만 보여 준다).
 */
import type { DatabaseKind, QueryResult } from '../types';

/** 아이콘을 고르는 연산 종류 */
export type PlanOpKind =
  | 'statement'
  | 'fullScan'
  | 'indexScan'
  | 'rowLookup'
  | 'join'
  | 'nestedLoop'
  | 'hash'
  | 'sort'
  | 'aggregate'
  | 'filter'
  | 'limit'
  | 'subquery'
  | 'setOp'
  | 'modify'
  | 'materialize'
  | 'other';

export interface PlanNode {
  id: string;
  /** 연산 이름 (예: Seq Scan on users, TABLE ACCESS FULL) */
  label: string;
  /** 대상 오브젝트 (테이블·인덱스 이름). 없으면 빈 문자열 */
  object: string;
  kind: PlanOpKind;
  /** 한 줄 요약 지표 (cost, rows 등) */
  metrics: { name: string; value: string }[];
  /** 펼쳤을 때 보이는 세부 줄 (Filter:, Index Cond:, 조건 정보 등) */
  details: string[];
  children: PlanNode[];
}

export interface PlanTree {
  roots: PlanNode[];
  /** 트리 밖의 정보 (Planning Time, Plan hash value, Note 등) */
  notes: string[];
  /** 가장 깊은 단계 (루트 = 1) */
  depth: number;
}

const cell = (v: { type: string; value?: unknown; exact?: string } | undefined): string =>
  !v || v.type === 'Null' || v.value === undefined || v.value === null ? '' : v.exact ?? String(v.value);

/** 연산 이름으로 종류를 고른다 (DB 공통 키워드) */
export const classifyOp = (text: string): PlanOpKind => {
  const s = text.toUpperCase();
  if (/\b(SELECT|INSERT|UPDATE|DELETE|MERGE) STATEMENT\b/.test(s)) return 'statement';
  if (/^(INSERT|UPDATE|DELETE)\b|^MERGE\b(?!.*\bJOIN\b)|\bMODIFYTABLE\b|\bLOAD AS SELECT\b/.test(s)) return 'modify';
  if (/\bNESTED LOOPS?\b/.test(s)) return 'nestedLoop';
  // Oracle SORT JOIN: 머지 조인을 위한 정렬
  if (/^SORT JOIN\b/.test(s)) return 'sort';
  if (/\b(HASH|MERGE|SEMI|ANTI|INNER|LEFT|RIGHT|FULL|OUTER|CARTESIAN)\b.*\bJOIN\b|\bJOIN\b/.test(s)) return 'join';
  if (/\bSTOPKEY\b|\bLIMIT\b|\bFETCH FIRST\b|^COUNT STOPKEY/.test(s)) return 'limit';
  if (/\b(AGGREGATE|GROUP BY|GROUPAGGREGATE|HASHAGGREGATE|WINDOW|WINDOWAGG|DISTINCT)\b|^UNIQUE\b(?!.*\bSCAN\b)|^AGGREGATE|^GROUP\b|\bUSE TEMP B-TREE FOR (GROUP BY|DISTINCT)\b/.test(s)) return 'aggregate';
  if (/\bSORT\b|\bORDER BY\b|\bFILESORT\b|\bINCREMENTAL SORT\b/.test(s)) return 'sort';
  if (/^HASH\b|\bHASH\b(?!.*JOIN)/.test(s)) return 'hash';
  if (/\bUNION\b|\bINTERSECT\b|\bEXCEPT\b|\bMINUS\b|\bCONCATENATION\b|\bAPPEND\b|\bCOMPOUND\b|\bSETOP\b/.test(s)) return 'setOp';
  if (/\bMATERIALI[SZ]E\b|\bTEMP TABLE\b|\bBUFFER SORT\b|\bCTE SCAN\b|\bCO-ROUTINE\b|\bTEMPORARY\b/.test(s)) return 'materialize';
  if (/\bBY (USER |GLOBAL |LOCAL )?INDEX ROWID\b|\bBY ROWID\b|\bBITMAP HEAP SCAN\b|\bTID SCAN\b|\bLOOKUP\b/.test(s)) return 'rowLookup';
  if (/\bINDEX\b|\bUSING (COVERING |PRIMARY )?(INTEGER PRIMARY )?KEY\b|\bSEARCH\b|\bBITMAP\b/.test(s)) return 'indexScan';
  if (/\bTABLE ACCESS FULL\b|\bSEQ SCAN\b|\bFULL SCAN\b|\bTABLE SCAN\b|^SCAN\b|\bPARALLEL SEQ SCAN\b/.test(s)) return 'fullScan';
  if (/\b(SUBQUERY|SUBPLAN|INITPLAN|VIEW|SUBQUERY SCAN|CORRELATED|DEPENDENT|DERIVED)\b/.test(s)) return 'subquery';
  if (/\bFILTER\b|\bRESULT\b/.test(s)) return 'filter';
  return 'other';
};

/** 트리의 가장 깊은 단계 */
const depthOf = (nodes: PlanNode[]): number => (nodes.length === 0 ? 0 : 1 + Math.max(...nodes.map((n) => depthOf(n.children))));

const finish = (roots: PlanNode[], notes: string[]): PlanTree | null =>
  roots.length === 0 ? null : { roots, notes: notes.filter((n) => n.trim() !== ''), depth: depthOf(roots) };

/* ---------------- SQLite: EXPLAIN QUERY PLAN ---------------- */

const fromSqlite = (data: QueryResult): PlanTree | null => {
  const names = data.columns.map((c) => c.name.toLowerCase());
  const [iId, iParent, iDetail] = [names.indexOf('id'), names.indexOf('parent'), names.indexOf('detail')];
  if (iId < 0 || iParent < 0 || iDetail < 0) return null;
  const byId = new Map<string, PlanNode>();
  const roots: PlanNode[] = [];
  for (const row of data.rows) {
    const id = cell(row.values[iId]);
    const parent = cell(row.values[iParent]);
    const detail = cell(row.values[iDetail]);
    // SCAN users / SEARCH users USING INDEX idx (id=?) / USE TEMP B-TREE FOR ORDER BY
    const m = /^(SCAN|SEARCH)\s+(?:TABLE\s+)?(\S+)(.*)$/i.exec(detail);
    let kind = classifyOp(detail);
    // SQLite 의 SCAN 은 인덱스로 훑을 수도 있다 (SCAN t USING COVERING INDEX i)
    if (m && /^SCAN$/i.test(m[1]) && /\bINDEX\b/i.test(m[3])) kind = 'indexScan';
    const node: PlanNode = { id: `s${id}`, label: detail, object: m ? m[2] : '', kind, metrics: [], details: [], children: [] };
    byId.set(id, node);
    const p = byId.get(parent);
    if (p && parent !== '0') p.children.push(node);
    else roots.push(node);
  }
  return finish(roots, []);
};

/* ---------------- 들여쓴 텍스트: PostgreSQL / MySQL FORMAT=TREE ---------------- */

/** 끝의 괄호 묶음 "(cost=0.00..1.05 rows=5 width=40) (actual time=... rows=5 loops=1)" 에서 지표를 뽑는다 */
const splitMetrics = (text: string): { label: string; metrics: { name: string; value: string }[] } => {
  const metrics: { name: string; value: string }[] = [];
  let label = text;
  for (;;) {
    const m = /\s*\(([^()]*=[^()]*)\)\s*$/.exec(label);
    // 지표 묶음만 뗀다 ("(id=o.customer_id)" 같은 조건은 이름에 남긴다)
    if (!m || !/^(actual\s+time|cost|rows)=/i.test(m[1].trim())) break;
    label = label.slice(0, m.index);
    const group = m[1];
    const actual = /^actual\b/i.test(group);
    const items: { name: string; value: string }[] = [];
    // MySQL TREE: "cost=1.25 rows=10", "actual time=0.1..0.2 rows=10 loops=1"
    for (const kv of group.replace(/^actual\s+/i, '').matchAll(/([A-Za-z_][\w ]*?)=(\S+)/g)) {
      items.push({ name: actual ? `actual ${kv[1].trim()}` : kv[1].trim(), value: kv[2] });
    }
    metrics.unshift(...items);
  }
  return { label: label.trim(), metrics };
};

/** "Seq Scan on users u" / "Index Scan using idx on t" / "Table scan on orders" 에서 대상 오브젝트 */
const objectOf = (label: string): string => {
  const m = /\b(?:on|using)\s+("?[\w$.]+"?)(?:\s+(?!using\b)"?[\w$]+"?)?\s*$/i.exec(label) ?? /\b(?:on|using)\s+("?[\w$.]+"?)/i.exec(label);
  return m ? m[1].replace(/"/g, '') : '';
};

const fromIndentedText = (lines: string[], prefix: string): PlanTree | null => {
  if (!lines.some((l) => l.trimStart().startsWith('->'))) {
    // "->" 가 없으면 노드 한 줄짜리 계획 (예: PostgreSQL "Result  (cost=...)")
    if (lines.length === 0 || !/\(cost=/.test(lines[0])) return null;
  }
  const roots: PlanNode[] = [];
  const notes: string[] = [];
  // 열린 노드: [들여쓰기, 노드]
  const stack: { indent: number; node: PlanNode }[] = [];
  let seq = 0;
  const isNodeLine = (trimmed: string, first: boolean) =>
    trimmed.startsWith('->') || (first && trimmed !== '') || /^(SubPlan|InitPlan|CTE)\b/.test(trimmed);
  lines.forEach((raw) => {
    const line = raw.replace(/\s+$/, '');
    const trimmed = line.trimStart();
    if (trimmed === '') return;
    const indent = line.length - trimmed.length;
    // 첫 노드 뒤에 맨 앞에서 시작하는 줄(Planning:, Execution Time 등)과 그 아래 줄은 노드가 아니라 트리 밖 정보다
    if (isNodeLine(trimmed, roots.length === 0) && !(stack.length > 0 && indent === 0 && /^[A-Z][\w ]*:/.test(trimmed))) {
      const body = trimmed.replace(/^->\s*/, '');
      const { label, metrics } = splitMetrics(body);
      const node: PlanNode = { id: `${prefix}${seq++}`, label, object: objectOf(label), kind: classifyOp(label), metrics, details: [], children: [] };
      // SubPlan/InitPlan 은 연산이 아니라 묶음이다
      if (/^(SubPlan|InitPlan)\b/.test(label)) node.kind = 'subquery';
      while (stack.length > 0 && stack[stack.length - 1].indent >= indent) stack.pop();
      if (stack.length === 0) roots.push(node);
      else stack[stack.length - 1].node.children.push(node);
      stack.push({ indent, node });
      return;
    }
    // 세부 줄: 들여쓰기가 더 작은 가장 가까운 노드에 붙인다. 맨 앞의 줄(Planning Time 등)은 트리 밖 정보
    while (stack.length > 0 && stack[stack.length - 1].indent >= indent && indent === 0) stack.pop();
    const owner = [...stack].reverse().find((s) => s.indent < indent);
    if (owner) owner.node.details.push(trimmed);
    else notes.push(trimmed);
  });
  return finish(roots, notes);
};

/* ---------------- MySQL / MariaDB: EXPLAIN 표 ---------------- */

/** MySQL EXPLAIN 의 type 컬럼 → 연산 종류 */
const mysqlAccessKind = (type: string, extra: string): PlanOpKind => {
  const t = type.toLowerCase();
  if (t === 'all') return 'fullScan';
  if (t === 'index') return /using index/i.test(extra) ? 'indexScan' : 'fullScan';
  if (['const', 'system', 'eq_ref', 'ref', 'ref_or_null', 'range', 'index_merge', 'unique_subquery', 'index_subquery', 'fulltext'].includes(t))
    return 'indexScan';
  return 'other';
};

const fromMysqlTable = (data: QueryResult): PlanTree | null => {
  const names = data.columns.map((c) => c.name.toLowerCase());
  const col = (n: string) => names.indexOf(n);
  if (col('id') < 0 || col('select_type') < 0 || col('table') < 0) return null;
  const groups = new Map<string, PlanNode>();
  const order: PlanNode[] = [];
  let seq = 0;
  for (const row of data.rows) {
    const get = (n: string) => (col(n) >= 0 ? cell(row.values[col(n)]) : '');
    const id = get('id') || '?';
    const selectType = get('select_type');
    const table = get('table');
    const type = get('type');
    const extra = get('extra');
    const metrics = (
      [
        ['type', type],
        ['key', get('key')],
        ['rows', get('rows')],
        ['filtered', get('filtered')],
      ] as [string, string][]
    )
      .filter(([, v]) => v !== '')
      .map(([name, value]) => ({ name, value }));
    const details = [
      get('possible_keys') && `possible_keys: ${get('possible_keys')}`,
      get('ref') && `ref: ${get('ref')}`,
      get('key_len') && `key_len: ${get('key_len')}`,
      ...extra.split(';').map((x) => x.trim()).filter(Boolean),
    ].filter(Boolean) as string[];
    const label = table ? `${type ? `${type.toUpperCase()} ` : ''}${table}` : extra || selectType;
    let kind = table ? mysqlAccessKind(type, extra) : classifyOp(extra || selectType);
    if (/<(union|derived|subquery)/i.test(table)) kind = /union/i.test(table) ? 'setOp' : 'materialize';
    const node: PlanNode = { id: `m${seq++}`, label, object: table, kind, metrics, details, children: [] };
    let g = groups.get(id);
    if (!g) {
      g = { id: `mg${id}`, label: `#${id} ${selectType}`, object: '', kind: /UNION/i.test(selectType) ? 'setOp' : /SIMPLE|PRIMARY/i.test(selectType) ? 'statement' : 'subquery', metrics: [], details: [], children: [] };
      groups.set(id, g);
      order.push(g);
    }
    g.children.push(node);
  }
  // id 가 하나면 묶음 없이 행만 보여 준다
  const roots = order.length === 1 ? order[0].children : order;
  return finish(roots, []);
};

/* ---------------- Oracle: DBMS_XPLAN.DISPLAY ---------------- */

const fromOracle = (lines: string[]): PlanTree | null => {
  const headerAt = lines.findIndex((l) => /^\|\s*Id\s*\|\s*Operation\s*\|/i.test(l.trim()));
  if (headerAt < 0) return null;
  const splitRow = (l: string) => {
    const s = l.trim();
    return s.slice(1, s.endsWith('|') ? -1 : undefined).split('|');
  };
  const header = splitRow(lines[headerAt]).map((h) => h.trim());
  const iId = 0;
  const iOp = header.findIndex((h) => /^Operation$/i.test(h));
  const iName = header.findIndex((h) => /^Name$/i.test(h));
  const roots: PlanNode[] = [];
  const byOpId = new Map<string, PlanNode>();
  const stack: { depth: number; node: PlanNode }[] = [];
  let end = headerAt + 1;
  for (let i = headerAt + 1; i < lines.length; i++) {
    const l = lines[i].trim();
    if (/^-+$/.test(l)) {
      // 헤더 아래 구분선 다음부터 행, 행 뒤의 구분선에서 끝
      if (byOpId.size > 0) {
        end = i + 1;
        break;
      }
      continue;
    }
    if (!l.startsWith('|')) {
      end = i;
      break;
    }
    const cells = splitRow(l);
    const opId = cells[iId].replace(/[^\d]/g, '');
    const opRaw = cells[iOp] ?? '';
    // 첫 칸 뒤 공백 하나는 표의 여백. 그 뒤 공백 수가 단계 (한 단계 = 1칸)
    const depth = Math.max(0, opRaw.length - opRaw.replace(/^\s+/, '').length - 1);
    const op = opRaw.trim();
    const name = iName >= 0 ? (cells[iName] ?? '').trim() : '';
    const metrics = header
      .map((h, k) => ({ name: h, value: (cells[k] ?? '').trim() }))
      .filter((m, k) => k !== iId && k !== iOp && k !== iName && m.value !== '' && m.name !== '');
    const node: PlanNode = {
      id: `o${opId}`,
      label: op,
      object: name,
      kind: classifyOp(op),
      metrics,
      details: [],
      children: [],
    };
    byOpId.set(opId, node);
    while (stack.length > 0 && stack[stack.length - 1].depth >= depth) stack.pop();
    if (stack.length === 0) roots.push(node);
    else stack[stack.length - 1].node.children.push(node);
    stack.push({ depth, node });
    end = i + 1;
  }
  // 앞 정보(Plan hash value)와 뒤 정보. "Predicate Information" 의 "1 - filter(...)" 는 그 연산의 세부 줄로 옮긴다
  const notes = lines.slice(0, headerAt).filter((l) => !/^-+$/.test(l.trim()));
  let section = '';
  let lastPred: PlanNode | null = null;
  for (const raw of lines.slice(end)) {
    const l = raw.trim();
    if (/^-+$/.test(l) || l === '') continue;
    if (/^Predicate Information\b/i.test(l)) {
      section = 'pred';
      continue;
    }
    if (/^[A-Z][\w /()-]*:?$/.test(l) && !/^\d/.test(l)) section = l;
    const m = section === 'pred' ? /^(\d+)\s+-\s+(.*)$/.exec(l) : null;
    if (m && byOpId.has(m[1])) {
      lastPred = byOpId.get(m[1])!;
      lastPred.details.push(m[2]);
    } else if (section === 'pred' && lastPred && /^\s{6,}/.test(raw)) {
      // 조건이 길어 다음 줄로 이어진 경우
      lastPred.details.push(l);
    } else {
      notes.push(l);
    }
  }
  return finish(roots, notes);
};

/* ---------------- 진입점 ---------------- */

/** 결과의 모든 텍스트 셀을 줄 단위로 (한 셀에 여러 줄이 든 MySQL FORMAT=TREE 도 처리) */
const textLines = (data: QueryResult): string[] =>
  data.rows.flatMap((r) => r.values.map(cell).join(' ').split(/\r?\n/));

export const buildPlanTree = (data: QueryResult | null | undefined, kind: DatabaseKind | undefined): PlanTree | null => {
  if (!data || data.columns.length === 0 || data.rows.length === 0) return null;
  try {
    if (kind === 'sqlite') return fromSqlite(data);
    if (kind === 'oracle') return fromOracle(textLines(data));
    if (kind === 'mysql' && data.columns.length > 1) return fromMysqlTable(data);
    if (data.columns.length === 1) return fromIndentedText(textLines(data), kind === 'mysql' ? 'y' : 'p');
    return null;
  } catch {
    return null;
  }
};
