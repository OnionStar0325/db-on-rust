import React, { useCallback, useEffect, useRef, useState } from 'react';
import { AlertCircle, Copy, KeyRound, Loader2, RefreshCw, Table2, Eye } from 'lucide-react';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/locales/ko';
import type { ConnectionProfile } from '../types';
import type { TableRef } from '../tabs/tabs';
import { fetchTableDefinition, getTableDef, onTableDef, putTableDef, TableDefinition } from '../tabs/tableDef';
import { localizeServerNote } from '../utils/serverNotes';

/** 하위 탭. 순서대로 보인다 */
const SECTIONS = ['columns', 'constraints', 'indexes', 'triggers', 'referenced_by', 'info', 'ddl'] as const;
type Section = (typeof SECTIONS)[number];

/** 탭 ID → 보고 있던 하위 탭 (탭을 바꿨다 돌아와도 유지) */
const lastSection = new Map<string, Section>();

interface Props {
  tabId: string;
  tableRef: TableRef;
  connection: ConnectionProfile | null;
  /** 탭 줄 (창마다 그린다) */
  tabBar: React.ReactNode;
  /** 서버가 찾은 실제 테이블이 탭의 대상과 다를 때 (스키마 생략, 대소문자, 시노님) */
  onResolved?: (tabId: string, ref: TableRef) => void;
}

const th = 'sticky top-0 z-[1] bg-jb-panel text-left font-semibold text-jb-muted px-2 py-1 border-b border-r border-jb-border whitespace-nowrap';
const td = 'px-2 py-0.5 border-b border-r border-jb-border align-top';
const mono = 'font-mono';

/** 표 하나. rows 의 각 칸은 이미 만든 노드 */
const Grid: React.FC<{ head: string[]; rows: React.ReactNode[][]; onRowClick?: (i: number) => void; selected?: number; testId?: string }> = ({
  head,
  rows,
  onRowClick,
  selected,
  testId,
}) => (
  <table className="min-w-full border-separate border-spacing-0 text-[11px]" data-testid={testId}>
    <thead>
      <tr>
        {head.map((h) => (
          <th key={h} className={th}>
            {h}
          </th>
        ))}
      </tr>
    </thead>
    <tbody className="select-text">
      {rows.map((r, i) => (
        <tr
          key={i}
          onClick={onRowClick ? () => onRowClick(i) : undefined}
          className={`${onRowClick ? 'cursor-pointer' : ''} ${selected === i ? 'bg-jb-accent/25' : 'hover:bg-jb-hover'}`}
        >
          {r.map((c, j) => (
            <td key={j} className={td}>
              {c}
            </td>
          ))}
        </tr>
      ))}
    </tbody>
  </table>
);

const list = (v: string[]) => <span className={mono}>{v.join(', ')}</span>;
const opt = (v: string | null | undefined) => (v ? <span className={mono}>{v}</span> : null);

export const TableDefinitionView: React.FC<Props> = ({ tabId, tableRef, connection, tabBar, onResolved }) => {
  const { t } = useI18n();
  const [def, setDef] = useState<TableDefinition | null>(() => getTableDef(tabId) ?? null);
  // 정의가 없으면 탭을 연 직후부터 읽는 중으로 보인다 (마운트 효과에서 읽기 시작)
  const [loading, setLoading] = useState(() => !getTableDef(tabId) && !!connection);
  const onResolvedRef = useRef(onResolved);
  onResolvedRef.current = onResolved;
  const [loadError, setLoadError] = useState<string | null>(null);
  const [section, setSectionState] = useState<Section>(() => lastSection.get(tabId) ?? 'columns');
  const [trigger, setTrigger] = useState(0);
  const [copied, setCopied] = useState(false);
  const seq = useRef(0);

  const setSection = (s: Section) => {
    lastSection.set(tabId, s);
    setSectionState(s);
  };

  const load = useCallback(async () => {
    if (!connection) return;
    const my = ++seq.current;
    setLoading(true);
    setLoadError(null);
    try {
      const d = await fetchTableDefinition(connection, tableRef.schema || null, tableRef.name);
      if (my !== seq.current) return;
      if (d.error) setLoadError(d.error);
      else {
        putTableDef(tabId, d);
        if (d.name && (d.name !== tableRef.name || (d.schema ?? '') !== tableRef.schema)) onResolvedRef.current?.(tabId, { schema: d.schema ?? '', name: d.name });
      }
    } catch (err) {
      if (my === seq.current) setLoadError(String(err));
    } finally {
      if (my === seq.current) setLoading(false);
    }
  }, [connection, tableRef.schema, tableRef.name, tabId]);
  const loadRef = useRef(load);
  loadRef.current = load;

  // 탭이 바뀌면 그 탭의 정의 (없으면 읽는다: 앱을 다시 시작해 복원한 탭)
  useEffect(() => {
    const cached = getTableDef(tabId);
    setDef(cached ?? null);
    setSectionState(lastSection.get(tabId) ?? 'columns');
    setTrigger(0);
    setLoadError(null);
    if (!cached) void loadRef.current();
    else setLoading(false);
    return onTableDef((id, reload) => {
      if (id !== tabId) return;
      if (reload) {
        void loadRef.current();
        return;
      }
      setDef(getTableDef(id) ?? null);
      setLoadError(null);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabId, connection?.id]);

  const count = (s: Section): number | null => {
    if (!def) return null;
    switch (s) {
      case 'columns':
        return def.columns.length;
      case 'constraints':
        return def.constraints.length;
      case 'indexes':
        return def.indexes.length;
      case 'triggers':
        return def.triggers.length;
      case 'referenced_by':
        return def.referenced_by.length;
      default:
        return null;
    }
  };

  const copyDdl = () => {
    if (!def?.ddl) return;
    void navigator.clipboard?.writeText(def.ddl).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };

  const sectionError = def?.errors?.[section];
  const empty = <div className="px-3 py-2 text-[11px] text-jb-muted">{t('tabledef.empty')}</div>;

  const body = (): React.ReactNode => {
    if (!def) return null;
    switch (section) {
      case 'columns': {
        // 컬럼과 연계된 트리거 (트리거 탭의 연계 컬럼을 컬럼 쪽에서 본다)
        const trig = (name: string) =>
          def.triggers.filter((g) => g.columns.some((c) => c.toLowerCase() === name.toLowerCase())).map((g) => g.name);
        return def.columns.length === 0
          ? empty
          : (
              <Grid
                testId="tabledef-columns"
                head={['#', t('tabledef.col.name'), t('tabledef.col.type'), t('tabledef.col.nullable'), t('tabledef.col.default'), 'PK', t('tabledef.col.triggers'), t('tabledef.col.comment')]}
                rows={def.columns.map((c) => [
                  <span className={`${mono} text-jb-muted`}>{c.position}</span>,
                  <span className={`${mono} flex items-center gap-1`}>
                    {c.pk && <KeyRound className="w-3 h-3 text-jb-key shrink-0" aria-label="PK" />}
                    {c.name}
                  </span>,
                  <span className={mono}>{c.data_type}</span>,
                  c.nullable ? 'Y' : <span className="text-jb-muted">N</span>,
                  opt(c.default),
                  opt(c.pk),
                  list(trig(c.name)),
                  c.comment,
                ])}
              />
            );
      }
      case 'constraints':
        return def.constraints.length === 0
          ? empty
          : (
              <Grid
                testId="tabledef-constraints"
                head={[t('tabledef.col.name'), t('tabledef.col.kind'), t('tabledef.col.columns'), t('tabledef.col.refTable'), t('tabledef.col.refColumns'), t('tabledef.col.onDelete'), t('tabledef.col.condition'), t('tabledef.col.status')]}
                rows={def.constraints.map((c) => [
                  <span className={mono}>{c.name}</span>,
                  c.kind,
                  list(c.columns),
                  opt(c.ref_table),
                  list(c.ref_columns),
                  c.on_delete,
                  opt(c.condition),
                  c.status,
                ])}
              />
            );
      case 'indexes':
        return def.indexes.length === 0
          ? empty
          : (
              <Grid
                testId="tabledef-indexes"
                head={[t('tabledef.col.name'), t('tabledef.col.unique'), t('tabledef.col.columns'), t('tabledef.col.indexType'), t('tabledef.col.status')]}
                rows={def.indexes.map((i) => [<span className={mono}>{i.name}</span>, i.unique ? 'Y' : <span className="text-jb-muted">N</span>, list(i.columns), i.index_type, i.status])}
              />
            );
      case 'triggers': {
        if (def.triggers.length === 0) return empty;
        const sel = def.triggers[Math.min(trigger, def.triggers.length - 1)];
        return (
          <div className="flex flex-col h-full min-h-0">
            <div className="shrink-0 max-h-[45%] overflow-auto border-b border-jb-border">
              <Grid
                testId="tabledef-triggers"
                head={[t('tabledef.col.name'), t('tabledef.col.timing'), t('tabledef.col.event'), t('tabledef.col.level'), t('tabledef.col.linkedColumns'), t('tabledef.col.status')]}
                selected={Math.min(trigger, def.triggers.length - 1)}
                onRowClick={setTrigger}
                rows={def.triggers.map((g) => [<span className={mono}>{g.name}</span>, g.timing, g.event, g.level, list(g.columns), g.status])}
              />
            </div>
            <pre className="flex-1 min-h-0 overflow-auto m-0 p-2 text-[12px] font-mono text-jb-text whitespace-pre select-text" data-testid="tabledef-trigger-body">
              {sel?.body ?? ''}
            </pre>
          </div>
        );
      }
      case 'referenced_by':
        return def.referenced_by.length === 0
          ? empty
          : (
              <Grid
                testId="tabledef-refs"
                head={[t('tabledef.col.name'), t('tabledef.col.refByTable'), t('tabledef.col.columns'), t('tabledef.col.thisColumns'), t('tabledef.col.onDelete')]}
                rows={def.referenced_by.map((r) => [<span className={mono}>{r.name}</span>, <span className={mono}>{r.table}</span>, list(r.columns), list(r.ref_columns), r.on_delete])}
              />
            );
      case 'info':
        return def.info.length === 0
          ? empty
          : (
              <Grid
                testId="tabledef-info"
                head={[t('tabledef.col.property'), t('tabledef.col.value')]}
                rows={[
                  [t('tabledef.info.schema'), <span className={mono}>{def.schema}</span>],
                  ...(def.via_synonym ? [[t('tabledef.info.synonym'), <span className={mono}>{def.via_synonym}</span>]] : []),
                  ...def.info.map(([k, v]) => [infoLabel(t, k), <span className="whitespace-pre-wrap">{v}</span>]),
                ]}
              />
            );
      case 'ddl':
        return !def.ddl ? (
          empty
        ) : (
          <div className="flex flex-col h-full min-h-0">
            <div className="shrink-0 flex items-center gap-2 px-2 py-1 border-b border-jb-border text-[11px]">
              <button onClick={copyDdl} className="flex items-center gap-1 px-2 py-0.5 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover">
                <Copy className="w-3 h-3" />
                {copied ? t('common.copied') : t('common.copy')}
              </button>
              {def.ddl_generated && (
                <span className="text-jb-muted">{t(def.ddl_note === 'no_privilege' ? 'tabledef.ddlNoPrivilege' : 'tabledef.ddlGenerated')}</span>
              )}
            </div>
            <pre className="flex-1 min-h-0 overflow-auto m-0 p-2 text-[12px] font-mono text-jb-text whitespace-pre select-text" data-testid="tabledef-ddl">
              {def.ddl}
            </pre>
          </div>
        );
    }
  };

  const isView = def?.object_type === 'VIEW';
  const env = connection?.environment.primary_color;
  return (
    <div className="flex-1 flex flex-col h-full w-full min-w-0 bg-jb-bg overflow-hidden" data-testid="table-definition">
      {/* 탭 줄: 콘솔 탭과 같이 접속 환경 색을 위쪽 선과 옅은 배경으로 칠한다 */}
      <div
        className="relative h-9 shrink-0 bg-jb-header border-b border-jb-border flex items-center px-2 select-none"
        style={env ? { backgroundImage: `linear-gradient(${env}1f, ${env}1f)` } : undefined}
        title={connection ? (typeof connection.environment.level === 'string' ? connection.environment.level.toUpperCase() : 'CUSTOM') : undefined}
      >
        {env && <span aria-hidden="true" className="absolute top-0 left-0 right-0 h-0.5" style={{ background: env }} />}
        <div className="flex-1 min-w-0 h-full">{tabBar}</div>
      </div>
      <div className="shrink-0 flex items-center gap-2 px-3 py-1.5 bg-jb-panel border-b border-jb-border text-[12px] min-w-0">
        {isView ? <Eye className="w-3.5 h-3.5 text-jb-icon shrink-0" /> : <Table2 className="w-3.5 h-3.5 text-jb-icon shrink-0" />}
        <span className="text-[10px] font-semibold text-jb-muted">{def?.object_type ?? 'TABLE'}</span>
        <span className="font-mono truncate select-text" title={`${tableRef.schema}.${tableRef.name}`}>
          {tableRef.schema ? `${tableRef.schema}.` : ''}
          {tableRef.name}
        </span>
        {def?.via_synonym && <span className="text-[11px] text-jb-muted truncate">← SYNONYM {def.via_synonym}</span>}
        <span className="flex-1" />
        {connection && <span className="text-[11px] text-jb-muted truncate">{connection.name}</span>}
        <button
          onClick={() => void load()}
          disabled={loading || !connection}
          title={t('tabledef.refresh')}
          aria-label={t('tabledef.refresh')}
          className="p-1 rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover disabled:opacity-40"
        >
          {loading ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <RefreshCw className="w-3.5 h-3.5" />}
        </button>
      </div>
      <div role="tablist" className="shrink-0 flex flex-wrap bg-jb-panel border-b border-jb-border text-[11px]">
        {SECTIONS.map((s) => {
          const n = count(s);
          const active = s === section;
          return (
            <button
              key={s}
              role="tab"
              aria-selected={active}
              data-testid={`tabledef-tab-${s}`}
              onClick={() => setSection(s)}
              className={`px-3 py-1 whitespace-nowrap ${active ? 'bg-jb-bg text-jb-accent border-b-2 border-b-jb-accent' : 'text-jb-muted hover:text-jb-text border-b-2 border-b-transparent'}`}
            >
              {t(`tabledef.tab.${s}` as MessageKey)}
              {n !== null && <span className="ml-1 text-jb-muted">{n}</span>}
              {def?.errors?.[s] && <AlertCircle className="inline w-3 h-3 ml-1 text-jb-error" />}
            </button>
          );
        })}
      </div>
      {!connection && <div className="px-3 py-2 text-[11px] text-jb-muted">{t('tabledef.noConnection')}</div>}
      {loadError && (
        <div role="alert" className="shrink-0 flex items-start gap-2 px-3 py-1.5 text-[11px] border-b border-jb-border">
          <AlertCircle className="w-3.5 h-3.5 mt-0.5 shrink-0 text-jb-error" />
          <span className="select-text text-jb-error whitespace-pre-wrap">{localizeServerNote(loadError, t)}</span>
        </div>
      )}
      {sectionError && (
        <div role="alert" className="shrink-0 flex items-start gap-2 px-3 py-1.5 text-[11px] border-b border-jb-border">
          <AlertCircle className="w-3.5 h-3.5 mt-0.5 shrink-0 text-jb-error" />
          <span className="select-text text-jb-error whitespace-pre-wrap">{t('tabledef.sectionFailed', { error: localizeServerNote(sectionError, t) })}</span>
        </div>
      )}
      <div className={`flex-1 min-h-0 ${section === 'triggers' || section === 'ddl' ? 'overflow-hidden' : 'overflow-auto'}`}>
        {!def && loading ? (
          <div className="flex items-center gap-2 px-3 py-2 text-[11px] text-jb-muted">
            <Loader2 className="w-3.5 h-3.5 animate-spin" />
            {t('tabledef.loading')}
          </div>
        ) : (
          body()
        )}
      </div>
    </div>
  );
};

/** 테이블 정보 키 → 화면 이름 (모르는 키는 그대로) */
const INFO_KEYS = [
  'object_type', 'owner', 'tablespace', 'num_rows', 'total_size', 'total_bytes', 'last_analyzed', 'created', 'last_ddl', 'updated',
  'status', 'partitioned', 'temporary', 'engine', 'auto_increment', 'collation', 'table_comment',
];
const infoLabel = (t: (k: MessageKey) => string, key: string) => (INFO_KEYS.includes(key) ? t(`tabledef.info.${key}` as MessageKey) : key);
