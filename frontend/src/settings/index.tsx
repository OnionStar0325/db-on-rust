import React, { createContext, useCallback, useContext, useEffect, useMemo, useState } from 'react';
import { setStoredItem } from '../utils/clientState';
import { DEFAULT_EDITOR, DEFAULT_EXEC, DEFAULT_KEYMAP, DEFAULT_TEMPLATES } from './defaults';
import type { ActionId, EditorOptions, ExecOptions, Keymap, LiveTemplate, Settings } from './types';

export type { ActionId, EditorOptions, ExecOptions, Keymap, LiveTemplate, Settings };
export { DEFAULT_EDITOR, DEFAULT_EXEC, DEFAULT_KEYMAP, DEFAULT_TEMPLATES };

const STORAGE_KEY = 'dbms.settings.v1';

const defaults = (): Settings => ({
  templates: DEFAULT_TEMPLATES.map((t) => ({ ...t })),
  exec: { ...DEFAULT_EXEC },
  keymap: { ...DEFAULT_KEYMAP },
  editor: { ...DEFAULT_EDITOR },
});

/** 저장된 값과 기본값을 병합 (새 옵션/액션이 추가돼도 깨지지 않도록) */
const load = (): Settings => {
  const base = defaults();
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return base;
    const saved = JSON.parse(raw) as Partial<Settings>;
    return {
      templates: Array.isArray(saved.templates) ? saved.templates : base.templates,
      exec: { ...base.exec, ...(saved.exec ?? {}) },
      keymap: { ...base.keymap, ...(saved.keymap ?? {}) },
      editor: { ...base.editor, ...(saved.editor ?? {}) },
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
  const resetTemplates = useCallback(
    () => setSettings((s) => ({ ...s, templates: DEFAULT_TEMPLATES.map((t) => ({ ...t })) })),
    [],
  );
  const resetKeymap = useCallback(() => setSettings((s) => ({ ...s, keymap: { ...DEFAULT_KEYMAP } })), []);

  const value = useMemo(
    () => ({ settings, setTemplates, setExec, setKeymap, setEditor, resetTemplates, resetKeymap }),
    [settings, setTemplates, setExec, setKeymap, setEditor, resetTemplates, resetKeymap],
  );
  return <SettingsContext.Provider value={value}>{children}</SettingsContext.Provider>;
};

export const useSettings = (): SettingsContextValue => {
  const ctx = useContext(SettingsContext);
  if (!ctx) throw new Error('useSettings must be used within SettingsProvider');
  return ctx;
};
