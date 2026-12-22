import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDownUp,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  CircleDot,
  Combine,
  Database,
  Filter,
  Hash,
  KeyRound,
  Layers,
  LucideIcon,
  Merge,
  Package,
  PencilLine,
  Repeat,
  Rows3,
  ScanLine,
  Scissors,
  Sigma,
} from 'lucide-react';
import { useI18n } from '../i18n';
import type { PlanNode, PlanOpKind, PlanTree } from '../utils/planTree';

/** 연산 종류별 아이콘 (색은 모두 color.icon: 장식용 색을 쓰지 않는다) */
const ICONS: Record<PlanOpKind, LucideIcon> = {
  statement: Database,
  fullScan: ScanLine,
  indexScan: KeyRound,
  rowLookup: Rows3,
  join: Merge,
  nestedLoop: Repeat,
  hash: Hash,
  sort: ArrowDownUp,
  aggregate: Sigma,
  filter: Filter,
  limit: Scissors,
  subquery: Layers,
  setOp: Combine,
  modify: PencilLine,
  materialize: Package,
  other: CircleDot,
};

/** 레벨 버튼 개수 상한 (그보다 깊은 계획은 모두 펼치기로) */
const MAX_LEVEL_BUTTONS = 9;

const expandable = (n: PlanNode) => n.children.length > 0 || n.details.length > 0;

/** depth 단계까지 펼친 노드 id (루트 = 1단계: 1이면 루트만 보이고 접힌다) */
const idsToLevel = (roots: PlanNode[], level: number): Set<string> => {
  const out = new Set<string>();
  const walk = (nodes: PlanNode[], depth: number) => {
    for (const n of nodes) {
      if (depth < level && expandable(n)) out.add(n.id);
      walk(n.children, depth + 1);
    }
  };
  walk(roots, 1);
  return out;
};

interface Row {
  node: PlanNode;
  depth: number;
  parent: PlanNode | null;
}

/**
 * 실행 계획 트리 (결과 패널의 "플랜 트리" 탭).
 * 노드마다 열고 접을 수 있고, 위 막대의 레벨 버튼으로 그 단계까지 한 번에 펼친다.
 * 키보드: 위/아래 이동, 오른쪽 펼치기(펼쳐져 있으면 첫 자식), 왼쪽 접기(접혀 있으면 부모), Home/End.
 */
export const PlanTreeView: React.FC<{ tree: PlanTree }> = ({ tree }) => {
  const { t } = useI18n();
  const [open, setOpen] = useState<Set<string>>(() => idsToLevel(tree.roots, Infinity));
  const [focusId, setFocusId] = useState<string | null>(tree.roots[0]?.id ?? null);
  const listRef = useRef<HTMLDivElement>(null);

  // 새 계획을 받으면 모두 펼친 상태로 시작
  useEffect(() => {
    setOpen(idsToLevel(tree.roots, Infinity));
    setFocusId(tree.roots[0]?.id ?? null);
  }, [tree]);

  const rows = useMemo(() => {
    const out: Row[] = [];
    const walk = (nodes: PlanNode[], depth: number, parent: PlanNode | null) => {
      for (const n of nodes) {
        out.push({ node: n, depth, parent });
        if (open.has(n.id)) walk(n.children, depth + 1, n);
      }
    };
    walk(tree.roots, 0, null);
    return out;
  }, [tree, open]);

  const toggle = (id: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const focusRow = (id: string) => {
    setFocusId(id);
    requestAnimationFrame(() => listRef.current?.querySelector<HTMLElement>(`[data-plan-id="${CSS.escape(id)}"]`)?.focus());
  };

  const onKeyDown = (e: React.KeyboardEvent, row: Row) => {
    const i = rows.indexOf(row);
    const { node } = row;
    const go = (r: Row | undefined) => {
      if (!r) return;
      e.preventDefault();
      focusRow(r.node.id);
    };
    switch (e.key) {
      case 'ArrowDown': return go(rows[i + 1]);
      case 'ArrowUp': return go(rows[i - 1]);
      case 'Home': return go(rows[0]);
      case 'End': return go(rows[rows.length - 1]);
      case 'ArrowRight':
        e.preventDefault();
        if (expandable(node) && !open.has(node.id)) toggle(node.id);
        else if (node.children.length > 0) focusRow(node.children[0].id);
        return;
      case 'ArrowLeft':
        e.preventDefault();
        if (open.has(node.id)) toggle(node.id);
        else if (row.parent) focusRow(row.parent.id);
        return;
      case 'Enter':
      case ' ':
        e.preventDefault();
        if (expandable(node)) toggle(node.id);
        return;
    }
  };

  const levels = Math.min(tree.depth, MAX_LEVEL_BUTTONS);
  const btn = 'p-1 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent';

  return (
    <div className="h-full flex flex-col min-h-0 text-[11px]">
      {/* 펼침 막대: 모두 펼치기/접기, 레벨까지 펼치기 */}
      <div className="shrink-0 flex items-center gap-0.5 px-2 py-0.5 border-b border-jb-border bg-jb-panel">
        <button type="button" title={t('plan.expandAll')} aria-label={t('plan.expandAll')} onClick={() => setOpen(idsToLevel(tree.roots, Infinity))} className={btn}>
          <ChevronsUpDown className="w-3.5 h-3.5" />
        </button>
        <button type="button" title={t('plan.collapseAll')} aria-label={t('plan.collapseAll')} onClick={() => setOpen(new Set())} className={btn}>
          <ChevronsDownUp className="w-3.5 h-3.5" />
        </button>
        {levels > 1 && (
          <>
            <span className="ml-2 mr-1 text-jb-muted">{t('plan.level')}</span>
            {Array.from({ length: levels }, (_, k) => k + 1).map((n) => (
              <button
                key={n}
                type="button"
                title={t('plan.expandToLevel', { n })}
                aria-label={t('plan.expandToLevel', { n })}
                onClick={() => setOpen(idsToLevel(tree.roots, n))}
                className={`${btn} min-w-[20px] font-mono tabular-nums`}
              >
                {n}
              </button>
            ))}
          </>
        )}
      </div>

      <div ref={listRef} role="tree" aria-label={t('plan.tabTree')} className="flex-1 min-h-0 overflow-auto py-1 select-text">
        {rows.map((row) => {
          const { node, depth } = row;
          const isOpen = open.has(node.id);
          const Icon = ICONS[node.kind];
          const canToggle = expandable(node);
          return (
            <div key={node.id} role="none">
              <div
                role="treeitem"
                aria-level={depth + 1}
                aria-expanded={canToggle ? isOpen : undefined}
                data-plan-id={node.id}
                tabIndex={focusId === node.id ? 0 : -1}
                onFocus={() => setFocusId(node.id)}
                onKeyDown={(e) => onKeyDown(e, row)}
                onClick={() => setFocusId(node.id)}
                onDoubleClick={() => canToggle && toggle(node.id)}
                className="flex items-center h-[22px] pr-3 whitespace-nowrap hover:bg-jb-hover focus:bg-jb-hover outline-none focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent cursor-default"
                style={{ paddingLeft: 8 + depth * 16 }}
              >
                <button
                  type="button"
                  tabIndex={-1}
                  aria-hidden
                  onClick={(e) => {
                    e.stopPropagation();
                    if (canToggle) toggle(node.id);
                  }}
                  className={`w-4 h-4 shrink-0 flex items-center justify-center text-jb-muted ${canToggle ? 'hover:text-jb-text' : 'invisible'}`}
                >
                  {isOpen ? <ChevronDown className="w-3 h-3" /> : <ChevronRight className="w-3 h-3" />}
                </button>
                <span title={t(`plan.kind.${node.kind}`)} className="shrink-0 ml-0.5 mr-1.5 flex">
                  <Icon className="w-3.5 h-3.5 text-jb-icon" aria-label={t(`plan.kind.${node.kind}`)} />
                </span>
                <span className="font-mono text-jb-text">{node.label}</span>
                {node.object && !node.label.includes(node.object) && <span className="ml-1.5 font-mono text-jb-text">{node.object}</span>}
                {node.metrics.length > 0 && (
                  <span className="ml-3 font-mono text-jb-muted tabular-nums">
                    {node.metrics.map((m) => `${m.name}=${m.value}`).join('  ')}
                  </span>
                )}
              </div>
              {/* 세부 줄 (조건, 정렬 키 등): 노드를 펼쳤을 때 자식보다 먼저 */}
              {isOpen &&
                node.details.map((d, k) => (
                  <div
                    key={k}
                    role="none"
                    className="h-[20px] flex items-center pr-3 whitespace-nowrap font-mono text-jb-muted"
                    style={{ paddingLeft: 8 + (depth + 1) * 16 + 22 }}
                  >
                    {d}
                  </div>
                ))}
            </div>
          );
        })}
        {tree.notes.length > 0 && (
          <div className="mt-2 mx-2 pt-1 border-t border-jb-border space-y-0.5">
            {tree.notes.map((n, k) => (
              <div key={k} className="font-mono text-jb-muted whitespace-pre-wrap">
                {n}
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
};
