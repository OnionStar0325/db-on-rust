import React, { createContext, useCallback, useContext, useEffect, useMemo, useState } from 'react';
import { setStoredItem } from '../utils/clientState';
import { DEFAULT_EDITOR, DEFAULT_EXEC, DEFAULT_KEYMAP, DEFAULT_TEMPLATES, DEFAULT_TERMINAL, KEYMAP_REV, defaultKeymap, migrateKeymapForMac, migrateNewTerminalKey } from './defaults';
import { isMac } from '../utils/keyLabel';
import type { ActionId, EditorOptions, ExecOptions, Keymap, LiveTemplate, Settings, TerminalOptions } from './types';

export type { ActionId, EditorOptions, ExecOptions, Keymap, LiveTemplate, Settings, TerminalOptions };
export { DEFAULT_EDITOR, DEFAULT_EXEC, DEFAULT_KEYMAP, DEFAULT_TEMPLATES };

const STORAGE_KEY = 'dbms.settings.v1';

const defaults = (): Settings => ({
  templates: DEFAULT_TEMPLATES.map((t) => ({ ...t })),
  exec: { ...DEFAULT_EXEC },
  keymap: defaultKeymap(isMac()),
  editor: { ...DEFAULT_EDITOR },
  terminal: { ...DEFAULT_TERMINAL },
  keymapRev: KEYMAP_REV,
});

/** 저장된 값과 기본값을 병합 (새 옵션/액션이 추가돼도 깨지지 않도록) */
const load = (): Settings => {
  const base = defaults();
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return base;
    const saved = JSON.parse(raw) as Partial<Settings>;
    let keymap = { ...base.keymap, ...(saved.keymap ?? {}) };
    // 예전 판으로 저장된 macOS 설정: 옛 기본값 그대로인 키를 Mac 기본 키로 (한 번만)
    if ((saved.keymapRev ?? 1) < 2 && isMac()) keymap = migrateKeymapForMac({ ...DEFAULT_KEYMAP, ...(saved.keymap ?? {}) });
    // 3 이전 판: 옛 기본값(Ctrl+') 그대로인 새 터미널 키를 지금 기본 키로 (한 번만)
    if ((saved.keymapRev ?? 1) < 3) keymap = migrateNewTerminalKey(keymap, isMac());
    return {
      templates: Array.isArray(saved.templates) ? saved.templates : base.templates,
      exec: { ...base.exec, ...(saved.exec ?? {}) },
      keymap,
      editor: { ...base.editor, ...(saved.editor ?? {}) },
      terminal: { ...base.terminal, ...(saved.terminal ?? {}) },
      keymapRev: KEYMAP_REV,
    };
  } catch {
    return base;
  }
};

interface SettingsContextValue {
  settings: Settings;
  setTemplates: (templates: LiveTemplate[]) => void;
  setExec: (exec: ExecOptions) => void;
  setKeymap: (keymap: Keymap) => void;
  setEditor: (editor: EditorOptions) => void;
  setTerminal: (terminal: TerminalOptions) => void;
  resetTemplates: () => void;
  resetKeymap: () => void;
}

const SettingsContext = createContext<SettingsContextValue | null>(null);

export const SettingsProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const [settings, setSettings] = useState<Settings>(load);

  useEffect(() => {
    try {
      setStoredItem(STORAGE_KEY, JSON.stringify(settings));
    } catch {
      /* 저장 불가 환경에서는 메모리에서만 유지 */
    }
  }, [settings]);

  const setTemplates = useCallback((templates: LiveTemplate[]) => setSettings((s) => ({ ...s, templates })), []);
  const setExec = useCallback((exec: ExecOptions) => setSettings((s) => ({ ...s, exec })), []);
  const setKeymap = useCallback((keymap: Keymap) => setSettings((s) => ({ ...s, keymap })), []);
  const setEditor = useCallback((editor: EditorOptions) => setSettings((s) => ({ ...s, editor })), []);
  const setTerminal = useCallback((terminal: TerminalOptions) => setSettings((s) => ({ ...s, terminal })), []);
  const resetTemplates = useCallback(
    () => setSettings((s) => ({ ...s, templates: DEFAULT_TEMPLATES.map((t) => ({ ...t })) })),
    [],
  );
  const resetKeymap = useCallback(() => setSettings((s) => ({ ...s, keymap: defaultKeymap(isMac()) })), []);

  const value = useMemo(
    () => ({ settings, setTemplates, setExec, setKeymap, setEditor, setTerminal, resetTemplates, resetKeymap }),
    [settings, setTemplates, setExec, setKeymap, setEditor, setTerminal, resetTemplates, resetKeymap],
  );
  return <SettingsContext.Provider value={value}>{children}</SettingsContext.Provider>;
};

export const useSettings = (): SettingsContextValue => {
  const ctx = useContext(SettingsContext);
  if (!ctx) throw new Error('useSettings must be used within SettingsProvider');
  return ctx;
};
