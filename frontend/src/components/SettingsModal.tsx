import React, { useEffect, useState } from 'react';
import { useMessage } from './MessageDialog';
import { X, Plus, Trash2, RotateCcw } from 'lucide-react';
import { useI18n, MessageKey } from '../i18n';
import { ActionId, LiveTemplate, useSettings } from '../settings';
import { ACTION_IDS, comboFromEvent } from '../settings/keymap';
import { formatKey } from '../utils/keyLabel';
import { EDITOR_FONT_FAMILY, EDITOR_FONT_MAX, EDITOR_FONT_MIN, EDITOR_FONT_SIZE } from '../settings/defaults';
import { StorageTab } from './StorageTab';
import { ShellList, fetchShells } from '../terminal/terminalStore';

type Tab = 'templates' | 'editor' | 'execution' | 'keymap' | 'terminal' | 'storage';

interface Props {
  isOpen: boolean;
  initialTab?: Tab;
  /** 접속 가져오기 등으로 접속 목록이 바뀌었을 때 */
  onConnectionsChanged?: () => void;
  /** 캐시 파일을 지웠을 때 */
  onCacheChanged?: () => void;
  onClose: () => void;
}

const inputCls =
  'w-full bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono';
const labelCls = 'block mb-1 text-[10px] text-jb-muted font-semibold uppercase tracking-wider';

export const SettingsModal: React.FC<Props> = ({ isOpen, initialTab = 'templates', onClose, onConnectionsChanged, onCacheChanged }) => {
  const { t } = useI18n();
  const [tab, setTab] = useState<Tab>(initialTab);

  useEffect(() => {
    if (isOpen) setTab(initialTab);
  }, [isOpen, initialTab]);

  useEffect(() => {
    if (!isOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [isOpen, onClose]);

  if (!isOpen) return null;

  const tabs: { id: Tab; label: string }[] = [
    { id: 'editor', label: t('settings.tab.editor') },
    { id: 'templates', label: t('settings.tab.templates') },
    { id: 'execution', label: t('settings.tab.execution') },
    { id: 'keymap', label: t('settings.tab.keymap') },
    { id: 'terminal', label: t('settings.tab.terminal') },
    { id: 'storage', label: t('settings.tab.storage') },
  ];

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="bg-jb-panel border border-jb-border rounded-lg w-full max-w-4xl h-[600px] max-h-full shadow-2xl overflow-hidden text-xs text-jb-text flex flex-col">
        <div className="flex items-center justify-between px-4 py-2.5 border-b border-jb-border bg-jb-header shrink-0">
          <h3 className="text-sm font-semibold">{t('settings.title')}</h3>
          <button onClick={onClose} title={t('common.close')} className="p-1 text-jb-muted hover:text-jb-text rounded hover:bg-jb-hover">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex-1 flex min-h-0">
          <nav className="w-44 shrink-0 border-r border-jb-border bg-jb-bg p-1.5 space-y-0.5">
            {tabs.map((x) => (
              <button
                key={x.id}
                onClick={() => setTab(x.id)}
                className={`w-full text-left px-2.5 py-1.5 rounded ${
                  tab === x.id ? 'bg-jb-hover text-jb-accent font-semibold' : 'text-jb-muted hover:text-jb-text hover:bg-jb-hover/60'
                }`}
              >
                {x.label}
              </button>
            ))}
          </nav>

          <div className="flex-1 min-w-0 min-h-0">
            {tab === 'editor' && <EditorTab />}
            {tab === 'templates' && <TemplatesTab />}
            {tab === 'execution' && <ExecutionTab />}
            {tab === 'keymap' && <KeymapTab />}
            {tab === 'terminal' && <TerminalTab />}
            {tab === 'storage' && (
              <StorageTab onConnectionsChanged={() => onConnectionsChanged?.()} onCacheChanged={() => onCacheChanged?.()} />
            )}
          </div>
        </div>
      </div>
    </div>
  );
};

/* ------------------------------------------------------------------ Live Templates */

const TemplatesTab: React.FC = () => {
  const { t } = useI18n();
  const message = useMessage();
  const { settings, setTemplates, resetTemplates } = useSettings();
  const list = settings.templates;
  const [selectedId, setSelectedId] = useState<string | null>(list[0]?.id ?? null);
  const selected = list.find((x) => x.id === selectedId) ?? null;

  const update = (patch: Partial<LiveTemplate>) =>
    setTemplates(list.map((x) => (x.id === selectedId ? { ...x, ...patch } : x)));

  const add = () => {
    const id = `user-${Date.now().toString(36)}`;
    setTemplates([...list, { id, abbr: '', description: t('lt.newDescription'), text: '', enabled: true }]);
    setSelectedId(id);
  };

  const remove = () => {
    if (!selected) return;
    const rest = list.filter((x) => x.id !== selected.id);
    setTemplates(rest);
    setSelectedId(rest[0]?.id ?? null);
  };

  const reset = async () => {
    if (await message.confirm({ message: t('lt.confirmReset'), danger: true })) {
      resetTemplates();
      setSelectedId(null);
    }
  };

  const dup = selected && selected.abbr && list.some((x) => x.id !== selected.id && x.enabled && x.abbr === selected.abbr);

  return (
    <div className="h-full flex min-h-0">
      <div className="w-56 shrink-0 border-r border-jb-border flex flex-col">
        <div className="p-2 border-b border-jb-border flex items-center space-x-1">
          <button onClick={add} title={t('lt.add')} className="p-1.5 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-text">
            <Plus className="w-3.5 h-3.5" />
          </button>
          <button onClick={remove} disabled={!selected} title={t('lt.delete')} className="p-1.5 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-error disabled:opacity-40">
            <Trash2 className="w-3.5 h-3.5" />
          </button>
          <button onClick={reset} title={t('lt.reset')} className="p-1.5 rounded hover:bg-jb-hover text-jb-muted hover:text-jb-text">
            <RotateCcw className="w-3.5 h-3.5" />
          </button>
        </div>
        <div className="flex-1 overflow-y-auto p-1 space-y-0.5">
          {list.map((x) => (
            <div
              key={x.id}
              onClick={() => setSelectedId(x.id)}
              className={`flex items-center justify-between px-2 py-1.5 rounded cursor-pointer ${
                selectedId === x.id ? 'bg-jb-hover' : 'hover:bg-jb-hover/60'
              } ${x.enabled ? '' : 'opacity-50'}`}
            >
              <span className="font-mono font-semibold text-jb-accent truncate">{x.abbr || '—'}</span>
              <span className="ml-2 text-[10px] text-jb-muted truncate">{x.description}</span>
            </div>
          ))}
        </div>
      </div>

      <div className="flex-1 min-w-0 overflow-y-auto p-4 space-y-3">
        {!selected ? (
          <div className="text-jb-muted">{t('lt.empty')}</div>
        ) : (
          <>
            <div className="grid grid-cols-12 gap-3">
              <div className="col-span-4">
                <label className={labelCls}>{t('lt.abbr')}</label>
                <input
                  value={selected.abbr}
                  onChange={(e) => update({ abbr: e.target.value.replace(/\s/g, '') })}
                  className={inputCls}
                  placeholder="sel"
                />
              </div>
              <div className="col-span-8">
                <label className={labelCls}>{t('lt.description')}</label>
                <input value={selected.description} onChange={(e) => update({ description: e.target.value })} className={inputCls} />
              </div>
            </div>
            {dup && <div className="text-jb-warn">{t('lt.dupAbbr')}</div>}

            <div>
              <label className={labelCls}>{t('lt.text')}</label>
              <textarea
                value={selected.text}
                onChange={(e) => update({ text: e.target.value })}
                rows={12}
                spellCheck={false}
                className={`${inputCls} resize-y leading-relaxed`}
              />
              <p className="mt-1.5 text-[11px] text-jb-muted leading-relaxed">{t('lt.hint')}</p>
            </div>

            <label className="flex items-center space-x-1.5 cursor-pointer w-fit">
              <input type="checkbox" checked={selected.enabled} onChange={(e) => update({ enabled: e.target.checked })} />
              <span>{t('lt.enabled')}</span>
            </label>
          </>
        )}
      </div>
    </div>
  );
};

/* ------------------------------------------------------------------ Query Execution */

/* ------------------------------------------------------------------ Terminal */

/** 통합 터미널: 새 터미널에 쓸 기본 셸 (서버가 이 OS 에서 찾은 셸 중에서) */
const TerminalTab: React.FC = () => {
  const { t } = useI18n();
  const { settings, setTerminal } = useSettings();
  const [list, setList] = useState<ShellList | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    fetchShells().then(setList, () => setFailed(true));
  }, []);
  const chosen = settings.terminal.defaultShell;
  const serverDefault = list?.shells.find((s) => s.id === list.default);
  const missing = !!list?.enabled && !!chosen && !list.shells.some((s) => s.id === chosen);

  return (
    <div className="h-full overflow-y-auto p-4 space-y-4">
      {failed ? (
        <div className="text-[11px] text-jb-error">{t('terminal.loadFailed')}</div>
      ) : !list ? (
        <div className="text-[11px] text-jb-muted">{t('settings.terminal.loading')}</div>
      ) : !list.enabled ? (
        <div className="text-[11px] text-jb-muted">{t('settings.terminal.disabled')}</div>
      ) : (
        <div className="space-y-1.5">
          <label htmlFor="terminal-default-shell" className="font-semibold block">
            {t('settings.terminal.defaultShell')}
          </label>
          <select
            id="terminal-default-shell"
            value={missing ? '' : chosen}
            onChange={(e) => setTerminal({ ...settings.terminal, defaultShell: e.target.value })}
            className="w-72 bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent"
          >
            <option value="">{t('settings.terminal.serverDefault', { name: serverDefault?.name ?? '-' })}</option>
            {list.shells.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
          {missing && <div className="text-[11px] text-jb-warn">{t('settings.terminal.missing', { id: chosen })}</div>}
          <div className="text-[11px] text-jb-muted leading-relaxed">
            {t('settings.terminal.defaultShellHint', { key: formatKey(settings.keymap.newTerminal) })}
          </div>
          <ul className="mt-2 space-y-0.5 text-[11px] text-jb-muted font-mono select-text">
            {list.shells.map((s) => (
              <li key={s.id}>
                {s.name}: {[s.path, ...s.args].join(' ')}
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
};

const ExecutionTab: React.FC = () => {
  const { t } = useI18n();
  const { settings, setExec } = useSettings();
  const exec = settings.exec;

  const rows: { key: 'confirmDml' | 'warnNoWhere' | 'scriptStopOnError' | 'prefetch'; label: MessageKey; desc: MessageKey }[] = [
    { key: 'prefetch', label: 'exec.prefetch', desc: 'exec.prefetchDesc' },
    { key: 'confirmDml', label: 'exec.confirmDml', desc: 'exec.confirmDmlDesc' },
    { key: 'warnNoWhere', label: 'exec.warnNoWhere', desc: 'exec.warnNoWhereDesc' },
    { key: 'scriptStopOnError', label: 'exec.scriptStop', desc: 'exec.scriptStopDesc' },
  ];

  const presets = [100, 500, 1000, 5000, 0];
  const timeoutPresets = [60, 300, 600, 0];

  return (
    <div className="h-full overflow-y-auto p-4 space-y-4">
      <div className="space-y-1.5">
        <div className="font-semibold">{t('exec.fetchSize')}</div>
        <div className="flex items-center space-x-2">
          <input
            type="number"
            min={0}
            step={100}
            value={exec.fetchSize}
            onChange={(e) => setExec({ ...exec, fetchSize: Math.max(0, Math.floor(Number(e.target.value) || 0)) })}
            className="w-28 bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono"
          />
          {presets.map((p) => (
            <button
              key={p}
              onClick={() => setExec({ ...exec, fetchSize: p })}
              className={`px-2 py-1 rounded border text-[11px] ${
                exec.fetchSize === p ? 'border-jb-accent text-jb-accent' : 'border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover'
              }`}
            >
              {p === 0 ? t('exec.fetchAll') : p}
            </button>
          ))}
        </div>
        <div className="text-[11px] text-jb-muted leading-relaxed">{t('exec.fetchSizeDesc')}</div>
      </div>

      <div className="space-y-1.5">
        <div className="font-semibold">{t('exec.timeout')}</div>
        <div className="flex items-center space-x-2">
          <input
            type="number"
            min={0}
            step={30}
            value={exec.queryTimeoutSec}
            onChange={(e) => setExec({ ...exec, queryTimeoutSec: Math.max(0, Math.floor(Number(e.target.value) || 0)) })}
            className="w-28 bg-jb-bg border border-jb-border text-jb-text text-xs rounded px-2 py-1.5 focus:outline-none focus:border-jb-accent font-mono"
          />
          <span className="text-[11px] text-jb-muted">{t('exec.timeoutUnit')}</span>
          {timeoutPresets.map((p) => (
            <button
              key={p}
              onClick={() => setExec({ ...exec, queryTimeoutSec: p })}
              className={`px-2 py-1 rounded border text-[11px] ${
                exec.queryTimeoutSec === p ? 'border-jb-accent text-jb-accent' : 'border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover'
              }`}
            >
              {p === 0 ? t('exec.timeoutNone') : p}
            </button>
          ))}
        </div>
        <div className="text-[11px] text-jb-muted leading-relaxed">{t('exec.timeoutDesc')}</div>
      </div>

      {rows.map((r) => (
        <label key={r.key} className="flex items-start space-x-2 cursor-pointer">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={exec[r.key]}
            onChange={(e) => setExec({ ...exec, [r.key]: e.target.checked })}
          />
          <span>
            <span className="block font-semibold">{t(r.label)}</span>
            <span className="block text-[11px] text-jb-muted leading-relaxed">{t(r.desc)}</span>
          </span>
        </label>
      ))}
    </div>
  );
};

/* ------------------------------------------------------------------ Keymap */

const KeymapTab: React.FC = () => {
  const { t } = useI18n();
  const { settings, setKeymap, resetKeymap } = useSettings();
  const keymap = settings.keymap;
  const [recording, setRecording] = useState<ActionId | null>(null);
  const [warn, setWarn] = useState<string | null>(null);

  const onKeyDown = (id: ActionId, e: React.KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Backspace' && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      setKeymap({ ...keymap, [id]: '' });
      setWarn(null);
      return;
    }
    if (e.key === 'Escape') {
      setRecording(null);
      return;
    }
    const combo = comboFromEvent(e.nativeEvent);
    if (!combo) return; // 수식키만 누른 경우
    const clash = ACTION_IDS.find((other) => other !== id && keymap[other] === combo);
    setWarn(clash ? t('keymap.conflict', { key: combo, action: t(`keymap.action.${clash}` as MessageKey) }) : null);
    setKeymap({ ...keymap, [id]: combo });
    setRecording(null);
  };

  return (
    <div className="h-full overflow-y-auto p-4 space-y-3">
      <div className="flex items-center justify-between">
        <p className="text-[11px] text-jb-muted">{t('keymap.hint')}</p>
        <button
          onClick={() => { resetKeymap(); setWarn(null); }}
          className="flex items-center space-x-1 px-2 py-1 rounded border border-jb-border text-jb-muted hover:text-jb-text hover:bg-jb-hover"
        >
          <RotateCcw className="w-3.5 h-3.5" />
          <span>{t('keymap.reset')}</span>
        </button>
      </div>
      {warn && <div className="text-jb-warn">{warn}</div>}

      <div className="border border-jb-border rounded divide-y divide-jb-border">
        {ACTION_IDS.map((id) => (
          <div key={id} className="flex items-center justify-between px-3 py-2">
            <span>{t(`keymap.action.${id}` as MessageKey)}</span>
            <input
              readOnly
              value={recording === id ? t('keymap.press') : formatKey(keymap[id]) || t('keymap.none')}
              onFocus={() => setRecording(id)}
              onBlur={() => setRecording(null)}
              onKeyDown={(e) => onKeyDown(id, e)}
              className={`w-48 text-center bg-jb-bg border rounded px-2 py-1 font-mono cursor-pointer focus:outline-none ${
                recording === id ? 'border-jb-accent text-jb-accent' : 'border-jb-border text-jb-text'
              }`}
            />
          </div>
        ))}
      </div>
    </div>
  );
};

/* ------------------------------------------------------------------ Editor */

/** 에디터 글꼴: 글꼴·크기·줄 높이·굵기·합자, Ctrl+휠 크기 조절. 바꾸면 바로 모든 SQL 에디터에 적용된다 */
const FONT_PRESETS = [
  "'JetBrains Mono', 'Fira Code', Consolas, monospace",
  "'D2Coding', Consolas, monospace",
  'Consolas, monospace',
  "'Cascadia Code', Consolas, monospace",
  "'Fira Code', monospace",
  'Menlo, Monaco, monospace',
  "'Courier New', monospace",
];
const LINE_HEIGHTS = [0, 1.2, 1.4, 1.5, 1.6, 1.8, 2];
const FONT_WEIGHTS = ['300', 'normal', '500', '600', 'bold'];
const FONT_SAMPLE = 'SELECT o.id, o.amount\n  FROM orders o\n WHERE o.status != 0 -- 가나다 0O 1lI';

const EditorFontSection: React.FC = () => {
  const { t } = useI18n();
  const { settings, setEditor } = useSettings();
  const e = settings.editor;
  const set = (patch: Partial<typeof e>) => setEditor({ ...e, ...patch });
  const size = e.fontSize || EDITOR_FONT_SIZE;
  const family = e.fontFamily?.trim() || EDITOR_FONT_FAMILY;
  const inputCls = 'bg-jb-bg border border-jb-border rounded px-2 py-1 text-xs focus:outline-none focus:border-jb-accent';
  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between">
        <div className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('editor.font')}</div>
        <button
          type="button"
          onClick={() => set({ fontFamily: EDITOR_FONT_FAMILY, fontSize: EDITOR_FONT_SIZE, lineHeight: 0, fontWeight: 'normal', fontLigatures: false })}
          className="px-2 py-0.5 text-[11px] rounded text-jb-muted hover:text-jb-text hover:bg-jb-hover"
        >
          {t('editor.fontReset')}
        </button>
      </div>
      <div className="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-2">
        <label htmlFor="editor-font-family" className="text-jb-muted">
          {t('editor.fontFamily')}
        </label>
        <div>
          <input
            id="editor-font-family"
            list="editor-font-presets"
            value={e.fontFamily ?? family}
            onChange={(ev) => set({ fontFamily: ev.target.value })}
            spellCheck={false}
            className={`${inputCls} w-full font-mono`}
          />
          <datalist id="editor-font-presets">
            {FONT_PRESETS.map((f) => (
              <option key={f} value={f} />
            ))}
          </datalist>
        </div>
        <label htmlFor="editor-font-size" className="text-jb-muted">
          {t('editor.fontSize')}
        </label>
        <div className="flex items-center space-x-2">
          <input
            id="editor-font-size"
            type="number"
            min={EDITOR_FONT_MIN}
            max={EDITOR_FONT_MAX}
            value={size}
            onChange={(ev) => {
              const n = Number(ev.target.value);
              if (Number.isFinite(n) && n > 0) set({ fontSize: Math.min(EDITOR_FONT_MAX, Math.max(EDITOR_FONT_MIN, Math.round(n))) });
            }}
            className={`${inputCls} w-20`}
          />
          <span className="text-jb-muted">px</span>
        </div>
        <label htmlFor="editor-line-height" className="text-jb-muted">
          {t('editor.lineHeight')}
        </label>
        <select id="editor-line-height" value={String(e.lineHeight ?? 0)} onChange={(ev) => set({ lineHeight: Number(ev.target.value) })} className={`${inputCls} w-32`}>
          {LINE_HEIGHTS.map((h) => (
            <option key={h} value={String(h)}>
              {h === 0 ? t('editor.lineHeightAuto') : `x ${h}`}
            </option>
          ))}
        </select>
        <label htmlFor="editor-font-weight" className="text-jb-muted">
          {t('editor.fontWeight')}
        </label>
        <select id="editor-font-weight" value={e.fontWeight || 'normal'} onChange={(ev) => set({ fontWeight: ev.target.value })} className={`${inputCls} w-32`}>
          {FONT_WEIGHTS.map((w) => (
            <option key={w} value={w}>
              {w}
            </option>
          ))}
        </select>
      </div>
      <label className="flex items-start space-x-2 cursor-pointer">
        <input type="checkbox" className="mt-0.5" checked={!!e.fontLigatures} onChange={(ev) => set({ fontLigatures: ev.target.checked })} />
        <span>
          <span className="block font-semibold">{t('editor.fontLigatures')}</span>
          <span className="block text-[11px] text-jb-muted leading-relaxed">{t('editor.fontLigaturesDesc')}</span>
        </span>
      </label>
      <label className="flex items-start space-x-2 cursor-pointer">
        <input type="checkbox" className="mt-0.5" checked={e.wheelZoom !== false} onChange={(ev) => set({ wheelZoom: ev.target.checked })} />
        <span>
          <span className="block font-semibold">{t('editor.wheelZoom')}</span>
          <span className="block text-[11px] text-jb-muted leading-relaxed">{t('editor.wheelZoomDesc', { min: EDITOR_FONT_MIN, max: EDITOR_FONT_MAX })}</span>
        </span>
      </label>
      {/* 미리보기 */}
      <div
        aria-label={t('editor.fontPreview')}
        className="px-3 py-2 rounded border border-jb-border bg-jb-bg text-jb-syntax-text whitespace-pre overflow-x-auto"
        style={{
          fontFamily: family,
          fontSize: size,
          lineHeight: e.lineHeight ? String(e.lineHeight) : undefined,
          fontWeight: e.fontWeight || 'normal',
          fontVariantLigatures: e.fontLigatures ? 'normal' : 'none',
        }}
      >
        {FONT_SAMPLE}
      </div>
    </div>
  );
};

const EditorTab: React.FC = () => {
  const { t } = useI18n();
  const { settings, setEditor } = useSettings();

  const scopes: { value: 'perConnection' | 'perTab'; label: 'editor.tabScopeConnection' | 'editor.tabScopePerTab'; desc: 'editor.tabScopeConnectionDesc' | 'editor.tabScopePerTabDesc' }[] = [
    { value: 'perConnection', label: 'editor.tabScopeConnection', desc: 'editor.tabScopeConnectionDesc' },
    { value: 'perTab', label: 'editor.tabScopePerTab', desc: 'editor.tabScopePerTabDesc' },
  ];
  const formatModes: { value: 'layout' | 'ast'; label: 'editor.formatModeLayout' | 'editor.formatModeAst'; desc: 'editor.formatModeLayoutDesc' | 'editor.formatModeAstDesc' }[] = [
    { value: 'layout', label: 'editor.formatModeLayout', desc: 'editor.formatModeLayoutDesc' },
    { value: 'ast', label: 'editor.formatModeAst', desc: 'editor.formatModeAstDesc' },
  ];

  return (
    <div className="h-full overflow-y-auto p-4 space-y-5">
      <div className="space-y-2">
        <div className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('editor.tabScope')}</div>
        {scopes.map((s) => (
          <label key={s.value} className="flex items-start space-x-2 cursor-pointer">
            <input
              type="radio"
              name="tabScope"
              className="mt-0.5"
              checked={settings.editor.tabScope === s.value}
              onChange={() => setEditor({ ...settings.editor, tabScope: s.value })}
            />
            <span>
              <span className="block font-semibold">{t(s.label)}</span>
              <span className="block text-[11px] text-jb-muted leading-relaxed">{t(s.desc)}</span>
            </span>
          </label>
        ))}
      </div>

      <div className="space-y-2">
        <div className="text-[10px] text-jb-muted font-semibold uppercase tracking-wider">{t('editor.formatMode')}</div>
        {formatModes.map((m) => (
          <label key={m.value} className="flex items-start space-x-2 cursor-pointer">
            <input
              type="radio"
              name="formatMode"
              className="mt-0.5"
              checked={settings.editor.formatMode === m.value}
              onChange={() => setEditor({ ...settings.editor, formatMode: m.value })}
            />
            <span>
              <span className="block font-semibold">{t(m.label)}</span>
              <span className="block text-[11px] text-jb-muted leading-relaxed">{t(m.desc)}</span>
            </span>
          </label>
        ))}
      </div>

      <EditorFontSection />

      <label className="flex items-start space-x-2 cursor-pointer">
        <input
          type="checkbox"
          className="mt-0.5"
          checked={settings.editor.singleTab}
          onChange={(e) => setEditor({ ...settings.editor, singleTab: e.target.checked })}
        />
        <span>
          <span className="block font-semibold">{t('editor.singleTab')}</span>
          <span className="block text-[11px] text-jb-muted leading-relaxed">{t('editor.singleTabDesc', { key: settings.keymap.switchTab })}</span>
        </span>
      </label>
    </div>
  );
};
