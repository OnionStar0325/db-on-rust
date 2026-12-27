import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { AlertCircle, AlertTriangle, Check, ChevronDown, Copy, X } from 'lucide-react';
import type { ConnectionProfile, MultiDbResult, MultiDbRun } from '../types';
import { MessageKey, useI18n } from '../i18n';
import { postJson } from '../utils/api';
import { rawOf, textOf } from '../utils/dataValue';
import { dbKindFromUrl } from '../utils/dbKind';
import {
  BadKeys, CellState, CompareOptions, DIFF_LINE_LIMIT, DIFF_ROW_LIMIT, DiffInput, DiffLine, DiffRow, DiffStatus, MultiDiffOptions,
  autoKeys, buildLines, compareSources, countRows, keyText, lineCell, linesToTsv, prepareDiff, usableKeys,
} from '../utils/multiDiff';

const ROW_H = 24;
const OVERSCAN = 12;
const STATUSES: DiffStatus[] = ['diff', 'missing', 'extra', 'unknown', 'same'];
const STATUS_KEY = {
  diff: 'mdiff.status.diff',
  missing: 'mdiff.status.missing',
  extra: 'mdiff.status.extra',
  unknown: 'mdiff.status.unknown',
  same: 'mdiff.status.same',
} as const satisfies Record<DiffStatus, MessageKey>;
const STATUS_MARK: Record<DiffStatus, string> = { diff: '≠', missing: '−', extra: '+', unknown: '?', same: '=' };
const STATUS_CLASS: Record<DiffStatus, string> = {
  diff: 'text-jb-warn',
  missing: 'text-jb-error',
  extra: 'text-jb-success',
  unknown: 'text-jb-muted',
  same: 'text-jb-muted',
};
const STATE_KEY = {
  present: 'mdiff.cell.present',
  absent: 'mdiff.cell.absent',
  unknown: 'mdiff.cell.unknown',
  noColumn: 'mdiff.cell.noColumn',
} as const satisfies Record<Exclude<CellState, 'value'>, MessageKey>;
const COMPARE_OPTIONS = [
  ['emptyAsNull', 'mdiff.opt.emptyAsNull'],
  ['trimTrailing', 'mdiff.opt.trimTrailing'],
  ['ignoreFraction', 'mdiff.opt.ignoreFraction'],
] as const satisfies readonly (readonly [keyof CompareOptions, MessageKey])[];

const FOCUS = 'focus-visible:outline focus-visible:outline-1 focus-visible:outline-jb-accent';
const TOOL_BTN = `shrink-0 flex items-center gap-1 px-1.5 py-0.5 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover disabled:opacity-40 disabled:cursor-not-allowed ${FOCUS}`;

/** 결과마다 PK 를 한 번만 조회한다 (보기를 오가도 다시 묻지 않는다) */
const pkCache = new WeakMap<MultiDbResult, Promise<string[]>>();
const loadPrimaryKeys = (result: MultiDbResult, conn: ConnectionProfile): Promise<string[]> => {
  const cached = pkCache.get(result);
  if (cached) return cached;
  const loading = postJson('/api/grid/context', {
    sql: result.sql,
    kind: dbKindFromUrl(conn.connection_url),
    connection_url: conn.connection_url,
    connection_id: conn.id,
  })
    .then(async (res) => (res.ok ? ((await res.json()) as { primary_keys?: string[] }).primary_keys ?? [] : []))
    .catch(() => [] as string[]);
  pkCache.set(result, loading);
  return loading;
};

/** 버튼을 누르면 체크 목록이 열린다. 패널이 낮아도 잘리지 않게 화면 기준으로 띄운다 */
const CheckMenu: React.FC<{
  label: string;
  title?: string;
  highlight?: boolean;
  items: { id: string; label: string; checked: boolean }[];
  onToggle: (id: string) => void;
  /** 목록 아래 버튼 (예: PK 로 되돌리기) */
  action?: { label: string; onClick: () => void };
}> = ({ label, title, highlight, items, onToggle, action }) => {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [needle, setNeedle] = useState('');
  const [pos, setPos] = useState<React.CSSProperties>({});
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!open || !btnRef.current) return;
    const b = btnRef.current.getBoundingClientRect();
    const below = window.innerHeight - b.bottom - 8;
    const above = b.top - 8;
    const left = Math.max(4, Math.min(b.left, window.innerWidth - 264));
    setPos(below >= 200 || below >= above ? { left, top: b.bottom + 2, maxHeight: Math.min(320, below) } : { left, bottom: window.innerHeight - b.top + 2, maxHeight: Math.min(320, above) });
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const at = e.target as Node;
      if (!menuRef.current?.contains(at) && !btnRef.current?.contains(at)) setOpen(false);
    };
    const close = () => setOpen(false);
    window.addEventListener('mousedown', onDown);
    window.addEventListener('resize', close);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('resize', close);
    };
  }, [open]);
  const shown = items.filter((i) => i.label.toLowerCase().includes(needle.trim().toLowerCase()));
  return (
    <>
      <button
        ref={btnRef}
        type="button"
        title={title}
        aria-haspopup="true"
        aria-expanded={open}
        onClick={() => {
          setNeedle('');
          setOpen((v) => !v);
        }}
        className={`${TOOL_BTN} ${highlight ? 'text-jb-text border-jb-accent' : ''}`}
      >
        <span className="max-w-[220px] truncate">{label}</span>
        <ChevronDown className="w-3 h-3" />
      </button>
      {open && (
        <div
          ref={menuRef}
          style={pos}
          onKeyDown={(e) => {
            if (e.key !== 'Escape') return;
            e.stopPropagation();
            setOpen(false);
            btnRef.current?.focus();
          }}
          className="fixed z-40 w-64 flex flex-col bg-jb-panel border border-jb-border rounded shadow-2xl py-1 text-xs text-jb-text"
        >
          {items.length > 8 && (
            <input
              autoFocus
              value={needle}
              onChange={(e) => setNeedle(e.target.value)}
              placeholder={t('mdiff.findColumn')}
              className="mx-2 mb-1 px-1.5 py-0.5 rounded bg-jb-bg border border-jb-border focus:border-jb-accent focus:outline-none text-[11px]"
            />
          )}
          <div className="overflow-y-auto min-h-0">
            {shown.map((i) => (
              <label key={i.id} className="flex items-center gap-2 px-3 py-1 hover:bg-jb-hover cursor-pointer">
                <input type="checkbox" checked={i.checked} onChange={() => onToggle(i.id)} className="accent-jb-accent shrink-0" />
                <span className="truncate" title={i.label}>{i.label}</span>
              </label>
            ))}
          </div>
          {action && (
            <button type="button" onClick={action.onClick} className="mt-1 border-t border-jb-border text-left px-3 py-1.5 hover:bg-jb-hover">
              {action.label}
            </button>
          )}
        </div>
      )}
    </>
  );
};

const toggled = <T,>(list: T[], item: T): T[] => (list.includes(item) ? list.filter((x) => x !== item) : [...list, item]);

interface MultiDiffViewProps {
  run: MultiDbRun;
  connections: ConnectionProfile[];
  options: MultiDiffOptions;
  onOptionsChange: (patch: Partial<MultiDiffOptions>) => void;
  /** 하단 패널의 필터 입력 */
  filterText: string;
}

/** 멀티 DB 결과의 차이 보기: 기준 DB 와 키가 같은 행을 맞춰 다른 곳만 보여 준다 */
export const MultiDiffView: React.FC<MultiDiffViewProps> = ({ run, connections, options, onOptionsChange, filterText }) => {
  const { t } = useI18n();
  const input = useMemo(() => prepareDiff(run, options.baseId), [run, options.baseId]);
  const { sources, columns } = input;
  const base = sources[0];

  // ---- 키: 직접 고른 것, 없으면 기준 DB 의 PK
  const baseResult = run.results.find((r) => r.connectionId === base?.id);
  const baseConn = connections.find((c) => c.id === base?.id);
  const [pk, setPk] = useState<{ of: MultiDbResult; names: string[] } | null>(null);
  useEffect(() => {
    if (!baseResult) return;
    let stale = false;
    const loading = baseConn && baseResult.sql ? loadPrimaryKeys(baseResult, baseConn) : Promise.resolve([]);
    void loading.then((names) => !stale && setPk({ of: baseResult, names }));
    return () => {
      stale = true;
    };
  }, [baseResult, baseConn]);
  const pkNames = pk && pk.of === baseResult ? pk.names : null;
  // 이번 결과에 없는 컬럼을 골라 두었으면 자동 선택으로 돌아간다
  const chosen = options.keys && usableKeys(input, options.keys) ? options.keys : null;
  const auto = useMemo(() => (pkNames ? autoKeys(input, pkNames) : null), [input, pkNames]);
  const keys = chosen ?? auto;
  const keyColumns = columns.filter((c) => c.inSources.length === sources.length);
  const nameOf = (id: string) => columns.find((c) => c.id === id)?.name ?? id.slice(id.indexOf(':') + 1);

  // ---- 비교
  const { excluded, emptyAsNull, trimTrailing, ignoreFraction } = options;
  const result = useMemo(
    () => (keys && sources.length > 1 ? compareSources(input, keys, excluded, { emptyAsNull, trimTrailing, ignoreFraction }) : null),
    [input, sources.length, keys, excluded, emptyAsNull, trimTrailing, ignoreFraction],
  );

  // ---- 거르기
  const [statuses, setStatuses] = useState<ReadonlySet<DiffStatus>>(() => new Set<DiffStatus>(['diff', 'missing', 'extra', 'unknown']));
  const [hidden, setHidden] = useState<string[]>([]);
  const [columnId, setColumnId] = useState<string | null>(null);
  const targets = useMemo(() => sources.flatMap((s, i) => (i > 0 && !hidden.includes(s.id) ? [i] : [])), [sources, hidden]);
  const rows = result?.ok ? result.rows : null;
  const counts = useMemo(() => (rows ? countRows(rows, targets) : null), [rows, targets]);
  const perTarget = useMemo(() => (rows ? sources.map((_s, i) => (i > 0 ? countRows(rows, [i]) : null)) : []), [rows, sources]);
  const diffColumns = useMemo(() => {
    const seen = new Set<number>();
    for (const r of rows ?? []) for (const d of r.diffs) for (const c of d ?? []) seen.add(c);
    return [...seen].sort((a, b) => a - b);
  }, [rows]);
  const column = columnId === null ? -1 : columns.findIndex((c) => c.id === columnId);
  const { lines, capped } = useMemo(
    () => (rows ? buildLines(input, rows, { statuses, targets, column: column < 0 ? null : column, text: filterText }) : { lines: [], capped: false }),
    [input, rows, statuses, targets, column, filterText],
  );

  // ---- 목록 (보이는 줄만 그린다)
  const listRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(400);
  const [active, setActive] = useState(0);
  const [detail, setDetail] = useState<DiffRow | null>(null);
  const hasList = !!rows;
  useEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setHeight(el.clientHeight));
    observer.observe(el);
    return () => observer.disconnect();
  }, [hasList]);
  useEffect(() => {
    if (listRef.current) listRef.current.scrollTop = 0;
    setScrollTop(0);
    setActive(0);
  }, [lines]);
  // 비교를 다시 하면 이전 행의 상세는 닫는다
  useEffect(() => setDetail(null), [rows]);

  const moveTo = (i: number) => {
    const next = Math.max(0, Math.min(lines.length - 1, i));
    setActive(next);
    if (detail && lines[next]) setDetail(lines[next].row);
    const el = listRef.current;
    if (!el) return;
    const top = next * ROW_H;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW_H * 2 > el.scrollTop + el.clientHeight) el.scrollTop = top + ROW_H * 2 - el.clientHeight;
  };
  const onListKey = (e: React.KeyboardEvent) => {
    const page = Math.max(1, Math.floor(height / ROW_H) - 2);
    const step = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page, Home: -lines.length, End: lines.length }[e.key];
    if (step !== undefined) moveTo(active + step);
    else if (e.key === 'Enter' && lines[active]) setDetail(lines[active].row);
    else if (e.key === 'Escape' && detail) setDetail(null);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  // ---- 복사
  const [copied, setCopied] = useState(false);
  const labels = {
    status: t('mdiff.col.status'),
    key: t('mdiff.col.key'),
    column: t('mdiff.col.column'),
    statuses: Object.fromEntries(STATUSES.map((s) => [s, t(STATUS_KEY[s])])) as Record<DiffStatus, string>,
    states: {
      present: t('mdiff.cell.present'),
      absent: t('mdiff.cell.absent'),
      unknown: t('mdiff.cell.unknown'),
      noColumn: t('mdiff.cell.noColumn'),
    },
  };
  const copy = () => {
    void navigator.clipboard?.writeText(linesToTsv(input, lines, targets, labels)).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  const truncated = sources.filter((s) => s.truncated);
  const partial = columns.filter((c) => c.inSources.length < sources.length);
  const chosenOptions = COMPARE_OPTIONS.filter(([k]) => options[k]).length;
  const shownSources = [0, ...targets];
  const grid = { gridTemplateColumns: `92px minmax(120px,1fr) minmax(110px,1fr) repeat(${shownSources.length}, minmax(140px,2fr))`, minWidth: 322 + shownSources.length * 140 };
  const first = Math.max(0, Math.floor(scrollTop / ROW_H) - OVERSCAN);
  const last = Math.min(lines.length, Math.ceil((scrollTop + height) / ROW_H) + OVERSCAN);

  const notice = (body: React.ReactNode) => <div className="p-3 text-[11px] text-jb-muted select-text">{body}</div>;

  return (
    <div data-testid="multi-diff" className="flex-1 min-h-0 flex flex-col bg-jb-bg text-[11px]">
      {/* 비교 설정 */}
      <div className="shrink-0 flex flex-wrap items-center gap-1.5 px-2 py-1 bg-jb-panel border-b border-jb-border">
        {base && (
          <label className="flex items-center gap-1 text-jb-muted">
            <span>{t('mdiff.base')}</span>
            <select
              value={base.id}
              onChange={(e) => onOptionsChange({ baseId: e.target.value })}
              className={`max-w-[160px] bg-jb-bg border border-jb-border rounded px-1 py-0.5 text-jb-text ${FOCUS}`}
            >
              {run.results.filter((r) => sources.some((s) => s.id === r.connectionId)).map((r) => (
                <option key={r.connectionId} value={r.connectionId}>{r.connectionName}</option>
              ))}
            </select>
          </label>
        )}
        {sources.length > 1 && (
          <>
            <CheckMenu
              label={keys ? t(chosen ? 'mdiff.key' : 'mdiff.keyAuto', { cols: keys.map(nameOf).join(', ') }) : t('mdiff.keyPick')}
              title={t('mdiff.keyTitle')}
              highlight={!keys && pkNames !== null}
              items={keyColumns.map((c) => ({ id: c.id, label: c.name, checked: !!keys?.includes(c.id) }))}
              onToggle={(id) => {
                const next = toggled(keys ?? [], id);
                onOptionsChange({ keys: next.length > 0 ? next : null });
              }}
              action={chosen && auto ? { label: t('mdiff.keyReset'), onClick: () => onOptionsChange({ keys: null }) } : undefined}
            />
            <CheckMenu
              label={t('mdiff.exclude', { n: columns.filter((c) => excluded.includes(c.id)).length })}
              title={t('mdiff.excludeTitle')}
              items={columns.filter((c) => !keys?.includes(c.id)).map((c) => ({ id: c.id, label: c.name, checked: excluded.includes(c.id) }))}
              onToggle={(id) => onOptionsChange({ excluded: toggled(excluded, id) })}
            />
            <CheckMenu
              label={t('mdiff.options', { n: chosenOptions })}
              title={t('mdiff.optionsTitle')}
              items={COMPARE_OPTIONS.map(([id, label]) => ({ id, label: t(label), checked: options[id] }))}
              onToggle={(id) => {
                const k = id as keyof CompareOptions;
                onOptionsChange({ [k]: !options[k] });
              }}
            />
          </>
        )}
        {input.excluded.map((s) => (
          <span key={s.id} title={s.error ?? t('mdiff.notSelect')} className="flex items-center gap-1 px-1.5 py-0.5 rounded border border-jb-border text-jb-text">
            <AlertCircle className="w-3 h-3 text-jb-error" />
            {t('mdiff.notCompared', { name: s.name })}
          </span>
        ))}
        {rows && (
          <button type="button" onClick={copy} disabled={lines.length === 0} title={t('mdiff.copyTitle')} className={`${TOOL_BTN} ml-auto`}>
            {copied ? <Check className="w-3 h-3 text-jb-success" /> : <Copy className="w-3 h-3" />}
            <span>{t(copied ? 'common.copied' : 'mdiff.copy')}</span>
          </button>
        )}
      </div>

      {/* 거르기: 상태, DB, 컬럼 */}
      {counts && (
        <div className="shrink-0 flex flex-wrap items-center gap-1.5 px-2 py-1 bg-jb-panel border-b border-jb-border">
          {STATUSES.filter((s) => s !== 'unknown' || counts.unknown > 0).map((s) => (
            <button
              key={s}
              type="button"
              aria-pressed={statuses.has(s)}
              onClick={() => setStatuses((v) => new Set(toggled([...v], s)))}
              className={`flex items-center gap-1 px-1.5 py-0.5 rounded border ${FOCUS} ${
                statuses.has(s) ? 'bg-jb-hover border-jb-borderLight text-jb-text' : 'border-jb-border text-jb-muted hover:bg-jb-hover'
              }`}
            >
              <span aria-hidden="true" className={`font-mono ${STATUS_CLASS[s]}`}>{STATUS_MARK[s]}</span>
              <span>{t(STATUS_KEY[s])}</span>
              <span className="font-mono">{counts[s].toLocaleString()}</span>
            </button>
          ))}
          <div className="h-3 w-px bg-jb-border mx-0.5" />
          {sources.map((s, i) => {
            const c = perTarget[i];
            if (!c) return null;
            const on = !hidden.includes(s.id);
            return (
              <button
                key={s.id}
                type="button"
                aria-pressed={on}
                onClick={() => setHidden((v) => toggled(v, s.id))}
                title={STATUSES.filter((x) => c[x] > 0).map((x) => `${t(STATUS_KEY[x])} ${c[x].toLocaleString()}`).join(' · ')}
                className={`flex items-center gap-1 px-1.5 py-0.5 rounded border ${FOCUS} ${
                  on ? 'bg-jb-hover border-jb-borderLight text-jb-text' : 'border-jb-border text-jb-muted hover:bg-jb-hover'
                }`}
              >
                <span className="w-2 h-2 rounded-full" style={{ backgroundColor: s.color }} />
                <span className="max-w-[140px] truncate">{s.name}</span>
              </button>
            );
          })}
          <select
            aria-label={t('mdiff.columnFilter')}
            title={t('mdiff.columnFilterTitle')}
            value={column < 0 ? '' : columnId ?? ''}
            onChange={(e) => setColumnId(e.target.value || null)}
            className={`max-w-[180px] bg-jb-bg border border-jb-border rounded px-1 py-0.5 text-jb-text ${FOCUS}`}
          >
            <option value="">{t('mdiff.allColumns')}</option>
            {columns.map((c, i) => (diffColumns.includes(i) || i === column ? <option key={c.id} value={c.id}>{c.name}</option> : null))}
          </select>
          <span className="text-jb-muted font-mono">{t('mdiff.lines', { n: lines.length.toLocaleString() })}</span>
        </div>
      )}

      {/* 경고 */}
      {truncated.length > 0 && (
        <div role="status" className="shrink-0 flex items-start gap-1.5 px-2 py-1 border-b border-jb-border text-jb-text">
          <AlertTriangle className="w-3 h-3 mt-0.5 text-jb-warn shrink-0" />
          <span>{t('mdiff.incomplete', { names: truncated.map((s) => s.name).join(', '), limit: DIFF_ROW_LIMIT.toLocaleString() })}</span>
        </div>
      )}
      {capped && (
        <div role="status" className="shrink-0 flex items-start gap-1.5 px-2 py-1 border-b border-jb-border text-jb-text">
          <AlertTriangle className="w-3 h-3 mt-0.5 text-jb-warn shrink-0" />
          <span>{t('mdiff.capped', { n: DIFF_LINE_LIMIT.toLocaleString() })}</span>
        </div>
      )}
      {sources.length > 1 && partial.length > 0 && (
        <div className="shrink-0 px-2 py-1 border-b border-jb-border text-jb-muted max-h-12 overflow-y-auto">
          {t('mdiff.partialColumns')}{' '}
          <span className="text-jb-text">
            {partial.map((c) => `${c.name} (${c.inSources.map((i) => sources[i].name).join(', ')})`).join(' · ')}
          </span>
        </div>
      )}

      {/* 본문 */}
      {sources.length < 2 ? (
        notice(t('mdiff.needTwo'))
      ) : !keys ? (
        notice(pkNames === null ? t('mdiff.loadingKey') : t('mdiff.noKey'))
      ) : result && !result.ok ? (
        <BadKeyList bad={result.bad} input={input} keyLabel={keys.map(nameOf).join(', ')} />
      ) : (
        <div className="flex-1 min-h-0 flex">
          <div
            ref={listRef}
            role="grid"
            aria-label={t('bottom.multiDiff')}
            aria-rowcount={lines.length}
            tabIndex={0}
            onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
            onKeyDown={onListKey}
            className="flex-1 min-w-0 overflow-auto focus:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-jb-accent"
          >
            <div role="row" style={{ ...grid, height: ROW_H }} className="sticky top-0 z-10 grid items-center bg-jb-panel border-b border-jb-border text-[10px] font-semibold text-jb-muted">
              <span role="columnheader" className="px-2 truncate">{labels.status}</span>
              <span role="columnheader" className="px-2 truncate">{t('mdiff.keyHeader', { cols: keys.map(nameOf).join(', ') })}</span>
              <span role="columnheader" className="px-2 truncate">{labels.column}</span>
              {shownSources.map((si) => (
                <span role="columnheader" key={si} className="px-2 flex items-center gap-1 min-w-0 text-jb-text">
                  <span className="w-2 h-2 rounded-full shrink-0" style={{ backgroundColor: sources[si].color }} />
                  <span className="truncate">{sources[si].name}</span>
                  {si === 0 && <span className="font-normal text-jb-muted shrink-0">{t('compare.baseline')}</span>}
                </span>
              ))}
            </div>
            {lines.length === 0 ? (
              notice(counts && counts.diff + counts.missing + counts.extra + counts.unknown === 0 ? t('mdiff.allSame') : t('mdiff.noLines'))
            ) : (
              <div style={{ height: lines.length * ROW_H, minWidth: grid.minWidth }} className="relative">
                {lines.slice(first, last).map((line, k) => (
                  <Line
                    key={first + k}
                    line={line}
                    top={(first + k) * ROW_H}
                    index={first + k}
                    active={first + k === active}
                    input={input}
                    shownSources={shownSources}
                    columns={grid.gridTemplateColumns}
                    onOpen={() => {
                      setActive(first + k);
                      setDetail(line.row);
                    }}
                  />
                ))}
              </div>
            )}
          </div>
          {detail && <RowDetail row={detail} input={input} keys={keys} excluded={excluded} onClose={() => setDetail(null)} />}
        </div>
      )}
    </div>
  );
};

/** 값 표시: NULL 과 빈 문자열을 구분해 보여 준다 */
const CellText: React.FC<{ state: CellState; value?: Parameters<typeof textOf>[0] }> = ({ state, value }) => {
  const { t } = useI18n();
  if (state !== 'value' || !value) return <span className="font-sans text-jb-muted">{t(STATE_KEY[state === 'value' ? 'noColumn' : state])}</span>;
  if (rawOf(value) === null) return <span className="text-jb-muted italic text-[10px]">null</span>;
  const text = textOf(value);
  if (text === '') return <span className="font-sans text-jb-muted text-[10px]">{t('mdiff.cell.empty')}</span>;
  // 끝 공백은 보이지 않으므로 점으로 표시한다
  const trail = /[ \t]+$/.exec(text)?.[0] ?? '';
  return (
    <>
      {text.slice(0, text.length - trail.length)}
      {trail && <span className="text-jb-muted" title={t('mdiff.cell.trailing', { n: trail.length })}>{'·'.repeat(trail.length)}</span>}
    </>
  );
};

const Line: React.FC<{
  line: DiffLine;
  top: number;
  index: number;
  active: boolean;
  input: DiffInput;
  shownSources: number[];
  columns: string;
  onOpen: () => void;
}> = ({ line, top, index, active, input, shownSources, columns, onOpen }) => {
  const { t } = useI18n();
  const key = keyText(line.row.key);
  return (
    <div
      role="row"
      aria-rowindex={index + 1}
      aria-selected={active}
      data-status={line.status}
      onClick={onOpen}
      style={{ top, height: ROW_H, gridTemplateColumns: columns }}
      className={`absolute inset-x-0 grid items-center border-b border-jb-border/40 cursor-pointer ${active ? 'bg-jb-accent/20' : 'hover:bg-jb-hover'}`}
    >
      <span role="gridcell" className={`px-2 truncate ${STATUS_CLASS[line.status]}`}>
        <span aria-hidden="true" className="inline-block w-3 font-mono">{STATUS_MARK[line.status]}</span>
        {t(STATUS_KEY[line.status])}
      </span>
      <span role="gridcell" className="px-2 truncate font-mono text-jb-text" title={key}>{key}</span>
      <span role="gridcell" className="px-2 truncate font-mono text-jb-text">{line.col >= 0 ? input.columns[line.col].name : ''}</span>
      {shownSources.map((si) => {
        const c = lineCell(input, line, si);
        return (
          <span
            role="gridcell"
            key={si}
            title={c.value && rawOf(c.value) !== null ? textOf(c.value).slice(0, 1000) : undefined}
            className={`px-2 h-full leading-6 truncate whitespace-pre font-mono text-jb-text border-l border-jb-border/40 ${c.differs ? 'bg-jb-warn/15 font-semibold' : ''}`}
          >
            <CellText state={c.state} value={c.value} />
          </span>
        );
      })}
    </div>
  );
};

/** 고른 행의 전체 컬럼을 DB 별로 나란히 */
const RowDetail: React.FC<{ row: DiffRow; input: DiffInput; keys: string[]; excluded: string[]; onClose: () => void }> = ({ row, input, keys, excluded, onClose }) => {
  const { t } = useI18n();
  const { sources, columns } = input;
  return (
    <section aria-label={t('mdiff.detail', { key: keyText(row.key) })} data-testid="multi-diff-detail" className="w-1/2 max-w-[720px] min-w-[260px] shrink-0 flex flex-col border-l border-jb-border">
      <div className="h-6 shrink-0 flex items-center gap-2 px-2 bg-jb-panel border-b border-jb-border">
        <span className="flex-1 truncate font-mono text-jb-text" title={keyText(row.key)}>{t('mdiff.detail', { key: keyText(row.key) })}</span>
        <button type="button" onClick={onClose} title={t('common.close')} aria-label={t('common.close')} className={`p-0.5 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover ${FOCUS}`}>
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
      <div className="flex-1 min-h-0 overflow-auto select-text">
        <table className="border-collapse text-left font-mono">
          <thead className="sticky top-0 z-10 bg-jb-panel text-jb-muted text-[10px]">
            <tr>
              <th className="sticky left-0 z-20 bg-jb-panel px-2 py-1 border-r border-b border-jb-border font-sans font-semibold min-w-[120px]">{t('mdiff.col.column')}</th>
              {sources.map((s, i) => (
                <th key={s.id} className="px-2 py-1 border-r border-b border-jb-border font-semibold text-jb-text min-w-[130px] whitespace-nowrap">
                  <span className="inline-block w-2 h-2 mr-1 rounded-full" style={{ backgroundColor: s.color }} />
                  {s.name}
                  {i === 0 && <span className="ml-1 font-sans font-normal text-jb-muted">{t('compare.baseline')}</span>}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {columns.map((c, col) => {
              const differs = row.diffs.some((d) => d?.includes(col));
              const skipped = excluded.includes(c.id) && !keys.includes(c.id);
              return (
                <tr key={c.id} className="border-b border-jb-border/40 align-top">
                  <th scope="row" className={`sticky left-0 bg-jb-panel px-2 py-1 border-r border-jb-border font-semibold whitespace-nowrap ${differs ? 'text-jb-warn' : 'text-jb-muted'}`}>
                    <span aria-hidden="true" className="inline-block w-3">{differs ? '≠' : ''}</span>
                    {c.name}
                    {keys.includes(c.id) && <span className="ml-1 font-sans font-normal text-[10px] text-jb-key">{t('mdiff.keyTag')}</span>}
                    {skipped && <span className="ml-1 font-sans font-normal text-[10px]">{t('mdiff.excludedTag')}</span>}
                  </th>
                  {sources.map((s, si) => {
                    const cell = lineCell(input, { row, status: 'diff', col }, si);
                    return (
                      <td key={s.id} className={`px-2 py-1 border-r border-jb-border/40 max-w-[320px] whitespace-pre-wrap break-words text-jb-text ${cell.differs ? 'bg-jb-warn/15 font-semibold' : ''}`}>
                        <CellText state={cell.state} value={cell.value} />
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </section>
  );
};

/** 키가 중복되거나 NULL 이라 비교를 멈췄을 때: DB 별로 그 키를 보여 준다 */
const BadKeyList: React.FC<{ bad: BadKeys[]; input: DiffInput; keyLabel: string }> = ({ bad, input, keyLabel }) => {
  const { t } = useI18n();
  return (
    <div role="alert" className="flex-1 min-h-0 overflow-auto p-3 space-y-2 select-text">
      <div className="flex items-start gap-1.5 text-jb-text">
        <AlertTriangle className="w-3.5 h-3.5 text-jb-warn shrink-0" />
        <span>{t('mdiff.badKeys', { cols: keyLabel })}</span>
      </div>
      {bad.map((b) => (
        <div key={b.source}>
          <div className="flex items-center gap-1 text-jb-text font-semibold">
            <span className="w-2 h-2 rounded-full" style={{ backgroundColor: input.sources[b.source].color }} />
            {input.sources[b.source].name}
          </div>
          {b.duplicateTotal > 0 && (
            <div className="mt-0.5 text-jb-muted">
              {t('mdiff.duplicateKeys', { n: b.duplicateTotal.toLocaleString() })}{' '}
              <span className="font-mono text-jb-text">{b.duplicates.map((d) => `${keyText(d.key)} ×${d.count}`).join(' · ')}</span>
              {b.duplicateTotal > b.duplicates.length && ' …'}
            </div>
          )}
          {b.nullTotal > 0 && (
            <div className="mt-0.5 text-jb-muted">
              {t('mdiff.nullKeys', { n: b.nullTotal.toLocaleString() })}{' '}
              <span className="font-mono text-jb-text">{b.nulls.map((d) => `(${keyText(d.key)})`).join(' · ')}</span>
              {b.nullTotal > b.nulls.length && ' …'}
            </div>
          )}
        </div>
      ))}
    </div>
  );
};
