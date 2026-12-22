import { describe, expect, it } from 'vitest';
import { buildPlanTree, classifyOp, PlanNode } from './planTree';
import type { QueryResult } from '../types';

const result = (columns: string[], rows: (string | number | null)[][]): QueryResult => ({
  columns: columns.map((name) => ({ name, data_type: 'Text', raw_type_name: 'TEXT', is_nullable: true, is_primary_key: false })),
  rows: rows.map((r) => ({
    values: r.map((v) => (v === null ? { type: 'Null' as const } : typeof v === 'number' ? { type: 'Int' as const, value: v } : { type: 'Text' as const, value: v })),
  })),
  total_rows: rows.length,
  affected_rows: 0,
  execution_time_ms: 0,
  explain: true,
});
const textPlan = (column: string, lines: string[]) => result([column], lines.map((l) => [l]));
/** 트리를 "단계 종류 이름" 줄로 펼친다 */
const flat = (nodes: PlanNode[], depth = 0): string[] =>
  nodes.flatMap((n) => [`${depth} ${n.kind} ${n.label}`, ...flat(n.children, depth + 1)]);

describe('buildPlanTree', () => {
  it('SQLite: builds the tree from id/parent', () => {
    const tree = buildPlanTree(
      result(
        ['id', 'parent', 'notused', 'detail'],
        [
          [2, 0, 0, 'SCAN o'],
          [5, 0, 0, 'SEARCH c USING INTEGER PRIMARY KEY (rowid=?)'],
          [9, 0, 0, 'SCAN i USING COVERING INDEX idx_items'],
          [14, 0, 0, 'USE TEMP B-TREE FOR ORDER BY'],
          [20, 0, 0, 'CORRELATED SCALAR SUBQUERY 1'],
          [24, 20, 0, 'SEARCH t USING INDEX idx_t (a=?)'],
        ],
      ),
      'sqlite',
    )!;
    expect(flat(tree.roots)).toEqual([
      '0 fullScan SCAN o',
      '0 indexScan SEARCH c USING INTEGER PRIMARY KEY (rowid=?)',
      '0 indexScan SCAN i USING COVERING INDEX idx_items',
      '0 sort USE TEMP B-TREE FOR ORDER BY',
      '0 subquery CORRELATED SCALAR SUBQUERY 1',
      '1 indexScan SEARCH t USING INDEX idx_t (a=?)',
    ]);
    expect(tree.roots[0].object).toBe('o');
    expect(tree.depth).toBe(2);
  });

  it('PostgreSQL: nests nodes by the "->" indent and keeps detail lines', () => {
    const tree = buildPlanTree(
      textPlan('QUERY PLAN', [
        'Sort  (cost=35.03..35.53 rows=200 width=44)',
        '  Sort Key: o.id',
        '  ->  Hash Join  (cost=1.09..27.39 rows=200 width=44)',
        '        Hash Cond: (o.customer_id = c.id)',
        '        ->  Seq Scan on doc_orders o  (cost=0.00..22.00 rows=1200 width=40)',
        "              Filter: (status = 'PAID'::text)",
        '        ->  Hash  (cost=1.04..1.04 rows=4 width=12)',
        '              ->  Index Scan using customers_pkey on customers c  (cost=0.15..1.04 rows=4 width=12)',
        'Planning Time: 0.120 ms',
      ]),
      'postgres',
    )!;
    expect(flat(tree.roots)).toEqual([
      '0 sort Sort',
      '1 join Hash Join',
      '2 fullScan Seq Scan on doc_orders o',
      '2 hash Hash',
      '3 indexScan Index Scan using customers_pkey on customers c',
    ]);
    const sort = tree.roots[0];
    expect(sort.metrics).toEqual([
      { name: 'cost', value: '35.03..35.53' },
      { name: 'rows', value: '200' },
      { name: 'width', value: '44' },
    ]);
    expect(sort.details).toEqual(['Sort Key: o.id']);
    expect(sort.children[0].details).toEqual(['Hash Cond: (o.customer_id = c.id)']);
    expect(sort.children[0].children[0].object).toBe('doc_orders');
    expect(sort.children[0].children[0].details).toEqual(["Filter: (status = 'PAID'::text)"]);
    expect(tree.notes).toEqual(['Planning Time: 0.120 ms']);
    expect(tree.depth).toBe(4);
  });

  it('PostgreSQL: reads EXPLAIN ANALYZE actual metrics and SubPlan groups', () => {
    const tree = buildPlanTree(
      textPlan('QUERY PLAN', [
        'Seq Scan on t  (cost=0.00..10.00 rows=5 width=4) (actual time=0.010..0.020 rows=3 loops=1)',
        '  Filter: (SubPlan 1)',
        '  SubPlan 1',
        '    ->  Result  (cost=0.00..0.01 rows=1 width=4) (actual time=0.001..0.001 rows=1 loops=3)',
      ]),
      'postgres',
    )!;
    expect(flat(tree.roots)).toEqual(['0 fullScan Seq Scan on t', '1 subquery SubPlan 1', '2 filter Result']);
    expect(tree.roots[0].metrics.map((m) => m.name)).toEqual(['cost', 'rows', 'width', 'actual time', 'actual rows', 'actual loops']);
  });

  it('PostgreSQL: EXPLAIN ANALYZE tail sections stay outside the tree (PostgreSQL 18 output)', () => {
    const tree = buildPlanTree(
      textPlan('QUERY PLAN', [
        'Sort  (cost=23.31..23.39 rows=33 width=19) (actual time=0.171..0.174 rows=50.00 loops=1)',
        '  Sort Key: o.amount DESC',
        '  Buffers: shared hit=10',
        '  InitPlan 1',
        '    ->  Aggregate  (cost=10.25..10.26 rows=1 width=32) (actual time=0.057..0.058 rows=1.00 loops=1)',
        '          ->  Seq Scan on plan_orders  (cost=0.00..9.00 rows=500 width=4) (actual time=0.004..0.025 rows=500.00 loops=1)',
        '  ->  Hash Join  (cost=6.36..12.21 rows=33 width=19) (actual time=0.139..0.158 rows=50.00 loops=1)',
        '        Hash Cond: (o.customer_id = c.id)',
        '        ->  Bitmap Heap Scan on plan_orders o  (cost=4.91..10.66 rows=33 width=12) (actual time=0.115..0.128 rows=50.00 loops=1)',
        '              ->  Bitmap Index Scan on ix_plan_orders_status  (cost=0.00..4.90 rows=100 width=0) (actual time=0.046..0.046 rows=100.00 loops=1)',
        '        ->  Hash  (cost=1.20..1.20 rows=20 width=15) (actual time=0.015..0.015 rows=20.00 loops=1)',
        '              ->  Seq Scan on plan_customers c  (cost=0.00..1.20 rows=20 width=15) (actual time=0.008..0.010 rows=20.00 loops=1)',
        'Planning:',
        '  Buffers: shared hit=4',
        'Planning Time: 0.139 ms',
        'Execution Time: 0.215 ms',
      ]),
      'postgres',
    )!;
    expect(flat(tree.roots)).toEqual([
      '0 sort Sort',
      '1 subquery InitPlan 1',
      '2 aggregate Aggregate',
      '3 fullScan Seq Scan on plan_orders',
      '1 join Hash Join',
      '2 rowLookup Bitmap Heap Scan on plan_orders o',
      '3 indexScan Bitmap Index Scan on ix_plan_orders_status',
      '2 hash Hash',
      '3 fullScan Seq Scan on plan_customers c',
    ]);
    expect(tree.roots[0].details).toEqual(['Sort Key: o.amount DESC', 'Buffers: shared hit=10']);
    expect(tree.notes).toEqual(['Planning:', 'Buffers: shared hit=4', 'Planning Time: 0.139 ms', 'Execution Time: 0.215 ms']);
  });

  it('PostgreSQL: one-node plan', () => {
    const tree = buildPlanTree(textPlan('QUERY PLAN', ['Result  (cost=0.00..0.01 rows=1 width=4)']), 'postgres')!;
    expect(flat(tree.roots)).toEqual(['0 filter Result']);
  });

  it('MySQL: groups the EXPLAIN table by id', () => {
    const cols = ['id', 'select_type', 'table', 'partitions', 'type', 'possible_keys', 'key', 'key_len', 'ref', 'rows', 'filtered', 'Extra'];
    const tree = buildPlanTree(
      result(cols, [
        [1, 'PRIMARY', 'o', null, 'ALL', null, null, null, null, 1200, '10.00', 'Using where; Using filesort'],
        [1, 'PRIMARY', 'c', null, 'eq_ref', 'PRIMARY', 'PRIMARY', '4', 'db.o.customer_id', 1, '100.00', null],
        [2, 'SUBQUERY', 'i', null, 'index', null, 'idx_items', '4', null, 50, '100.00', 'Using index'],
      ]),
      'mysql',
    )!;
    expect(flat(tree.roots)).toEqual([
      '0 statement #1 PRIMARY',
      '1 fullScan ALL o',
      '1 indexScan EQ_REF c',
      '0 subquery #2 SUBQUERY',
      '1 indexScan INDEX i',
    ]);
    const o = tree.roots[0].children[0];
    expect(o.metrics).toEqual([
      { name: 'type', value: 'ALL' },
      { name: 'rows', value: '1200' },
      { name: 'filtered', value: '10.00' },
    ]);
    expect(o.details).toEqual(['Using where', 'Using filesort']);
  });

  it('MySQL: a single id shows the rows without a group', () => {
    const tree = buildPlanTree(
      result(['id', 'select_type', 'table', 'type', 'key', 'rows', 'Extra'], [[1, 'SIMPLE', 'users', 'ALL', null, 3, null]]),
      'mysql',
    )!;
    expect(flat(tree.roots)).toEqual(['0 fullScan ALL users']);
  });

  it('MySQL: EXPLAIN FORMAT=TREE text in one cell', () => {
    const tree = buildPlanTree(
      textPlan('EXPLAIN', [
        "-> Nested loop inner join  (cost=2.20 rows=3)\n    -> Filter: (o.status = 'PAID')  (cost=1.15 rows=3)\n        -> Table scan on o  (cost=1.15 rows=10)\n    -> Single-row index lookup on c using PRIMARY (id=o.customer_id)  (cost=0.30 rows=1)",
      ]),
      'mysql',
    )!;
    expect(flat(tree.roots)).toEqual([
      '0 nestedLoop Nested loop inner join',
      "1 filter Filter: (o.status = 'PAID')",
      '2 fullScan Table scan on o',
      '1 rowLookup Single-row index lookup on c using PRIMARY (id=o.customer_id)',
    ]);
  });

  it('Oracle: reads the DBMS_XPLAN table and predicate section', () => {
    const tree = buildPlanTree(
      textPlan('PLAN_TABLE_OUTPUT', [
        'Plan hash value: 2949544139',
        ' ',
        '------------------------------------------------------------------------------------------',
        '| Id  | Operation                    | Name         | Rows  | Bytes | Cost (%CPU)| Time     |',
        '------------------------------------------------------------------------------------------',
        '|   0 | SELECT STATEMENT             |              |     1 |    38 |     4  (25)| 00:00:01 |',
        '|   1 |  SORT ORDER BY               |              |     1 |    38 |     4  (25)| 00:00:01 |',
        '|   2 |   NESTED LOOPS               |              |     1 |    38 |     3   (0)| 00:00:01 |',
        '|*  3 |    TABLE ACCESS FULL         | DOC_ORDERS   |     1 |    25 |     2   (0)| 00:00:01 |',
        '|   4 |    TABLE ACCESS BY INDEX ROWID| CUSTOMERS   |     1 |    13 |     1   (0)| 00:00:01 |',
        '|*  5 |     INDEX UNIQUE SCAN        | CUSTOMERS_PK |     1 |       |     0   (0)| 00:00:01 |',
        '------------------------------------------------------------------------------------------',
        ' ',
        'Predicate Information (identified by operation id):',
        '---------------------------------------------------',
        ' ',
        '   3 - filter("O"."STATUS"=\'PAID\')',
        '   5 - access("C"."ID"="O"."CUSTOMER_ID")',
        ' ',
        'Note',
        '-----',
        '   - dynamic statistics used: dynamic sampling (level=2)',
      ]),
      'oracle',
    )!;
    expect(flat(tree.roots)).toEqual([
      '0 statement SELECT STATEMENT',
      '1 sort SORT ORDER BY',
      '2 nestedLoop NESTED LOOPS',
      '3 fullScan TABLE ACCESS FULL',
      '3 rowLookup TABLE ACCESS BY INDEX ROWID',
      '4 indexScan INDEX UNIQUE SCAN',
    ]);
    const full = tree.roots[0].children[0].children[0].children[0];
    expect(full.object).toBe('DOC_ORDERS');
    expect(full.details).toEqual(['filter("O"."STATUS"=\'PAID\')']);
    expect(full.metrics.find((m) => m.name === 'Cost (%CPU)')?.value).toBe('2   (0)');
    expect(tree.notes).toContain('Plan hash value: 2949544139');
    expect(tree.notes.some((n) => n.includes('dynamic statistics'))).toBe(true);
    expect(tree.depth).toBe(5);
  });

  it('returns null for output it does not recognize', () => {
    expect(buildPlanTree(textPlan('x', ['hello', 'world']), 'postgres')).toBeNull();
    expect(buildPlanTree(result(['a', 'b'], [[1, 2]]), 'postgres')).toBeNull();
    expect(buildPlanTree(null, 'sqlite')).toBeNull();
  });
});

describe('classifyOp', () => {
  it.each([
    ['HASH JOIN', 'join'],
    ['MERGE JOIN', 'join'],
    ['SORT JOIN', 'sort'],
    ['TABLE ACCESS BY INDEX ROWID BATCHED', 'rowLookup'],
    ['INDEX FULL SCAN', 'indexScan'],
    ['Index lookup on o using ix_plan_orders_status', 'rowLookup'],
    ['Merge Join', 'join'],
    ['HASH GROUP BY', 'aggregate'],
    ['HashAggregate', 'aggregate'],
    ['COUNT STOPKEY', 'limit'],
    ['Limit', 'limit'],
    ['UNION-ALL', 'setOp'],
    ['Append', 'setOp'],
    ['VIEW', 'subquery'],
    ['Bitmap Heap Scan on t', 'rowLookup'],
    ['UPDATE', 'modify'],
    ['Materialize', 'materialize'],
    ['FILTER', 'filter'],
  ])('%s is %s', (op, kind) => expect(classifyOp(op)).toBe(kind));
});
