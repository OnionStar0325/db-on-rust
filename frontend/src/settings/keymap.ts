import type { ActionId } from './types';

export const ACTION_IDS: ActionId[] = [
  'run',
  'runNewResult',
  'runScript',
  'explain',
  'cancel',
  'format',
  'duplicateLine',
  'deleteLine',
  'settings',
  'switchTab',
  'switchConnection',
  'queryHistory',
  'newTab',
  'closeTab',
  'toggleColumnMode',
  'selectNextOccurrence',
  'unselectOccurrence',
  'closeTabAlt',
  'quickDefinition',
  'nextError',
  'expandSelection',
  'shrinkSelection',
  'expandSelectionAlt',
  'shrinkSelectionAlt',
  'commandPalette',
  'compareQueries',
  'newTerminal',
];

const NAMED: Record<string, string> = {
  Enter: 'Enter',
  Space: 'Space',
  Tab: 'Tab',
  Up: 'UpArrow',
  Down: 'DownArrow',
  Left: 'LeftArrow',
  Right: 'RightArrow',
  Delete: 'Delete',
  Backspace: 'Backspace',
  '/': 'Slash',
  '.': 'Period',
  ',': 'Comma',
  ';': 'Semicolon',
  '[': 'BracketLeft',
  ']': 'BracketRight',
  '\\': 'Backslash',
  "'": 'Quote',
  '`': 'Backquote',
};

/** "Ctrl+Shift+F10" → Monaco 키바인딩 숫자 (해석 불가 시 null) */
export const parseKeybinding = (monaco: any, combo: string): number | null => {
  const parts = combo.split('+').map((p) => p.trim()).filter(Boolean);
  if (parts.length === 0) return null;
  const key = parts[parts.length - 1];
  let code: number | undefined;
  if (/^[A-Z]$/.test(key)) code = monaco.KeyCode[`Key${key}`];
  else if (/^\d$/.test(key)) code = monaco.KeyCode[`Digit${key}`];
  else if (/^F\d{1,2}$/.test(key)) code = monaco.KeyCode[key];
  else if (NAMED[key]) code = monaco.KeyCode[NAMED[key]];
  if (code === undefined) return null;

  let mods = 0;
  for (const m of parts.slice(0, -1)) {
    if (m === 'Ctrl') mods |= monaco.KeyMod.CtrlCmd;
    else if (m === 'Shift') mods |= monaco.KeyMod.Shift;
    else if (m === 'Alt') mods |= monaco.KeyMod.Alt;
    else return null;
  }
  return mods | code;
};

const CODE_NAMES: Record<string, string> = {
  Enter: 'Enter',
  Space: 'Space',
  Tab: 'Tab',
  ArrowUp: 'Up',
  ArrowDown: 'Down',
  ArrowLeft: 'Left',
  ArrowRight: 'Right',
  Delete: 'Delete',
  Backspace: 'Backspace',
  Slash: '/',
  Period: '.',
  Comma: ',',
  Semicolon: ';',
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Quote: "'",
  Backquote: '`',
};

interface KeyLike {
  code: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

/** KeyboardEvent → "Ctrl+Shift+F10" (수식키만 눌렀으면 null) */
export const comboFromEvent = (e: KeyLike): string | null => {
  const code = e.code;
  let key: string | null = null;
  if (/^Key[A-Z]$/.test(code)) key = code.slice(3);
  else if (/^Digit\d$/.test(code)) key = code.slice(5);
  else if (/^F\d{1,2}$/.test(code)) key = code;
  else key = CODE_NAMES[code] ?? null;
  if (!key) return null;

  const mods: string[] = [];
  if (e.ctrlKey || e.metaKey) mods.push('Ctrl');
  if (e.altKey) mods.push('Alt');
  if (e.shiftKey) mods.push('Shift');
  return [...mods, key].join('+');
};
