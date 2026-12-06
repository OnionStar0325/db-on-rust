/**
 * 단축키 표시: 키맵 값("Ctrl+Shift+P")은 그대로 두고, macOS 에서만 화면에 보일 때 Mac 기호로 바꾼다.
 * 앱의 "Ctrl" 은 macOS 에서 Cmd 로 동작한다 (Monaco CtrlCmd, 전역 단축키는 metaKey 도 Ctrl 로 본다).
 *   Ctrl → ⌘, Alt → ⌥, Shift → ⇧, Enter → ↩ 처럼 기호로 붙여 쓰고 (⌘⇧P), 수정 키 순서는 macOS 관례(⌥⇧⌘)를 따른다.
 */

/** macOS 인지 (브라우저와 데스크톱 앱의 WebView 모두 navigator 로 판단) */
export const isMac = (): boolean => {
  if (typeof navigator === 'undefined') return false;
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = nav.userAgentData?.platform || nav.platform || nav.userAgent || '';
  return /mac/i.test(platform);
};

const MAC_MODS: Record<string, string> = { Alt: '⌥', Shift: '⇧', Ctrl: '⌘' };
const MAC_MOD_ORDER = ['Alt', 'Shift', 'Ctrl'];
const MAC_KEYS: Record<string, string> = {
  Enter: '↩',
  Backspace: '⌫',
  Delete: '⌦',
  Tab: '⇥',
  Esc: '⎋',
  Escape: '⎋',
  Up: '↑',
  Down: '↓',
  Left: '←',
  Right: '→',
  Space: 'Space',
};

/** 키맵 값 하나("Ctrl+Shift+P")를 표시용으로. mac 이 아니면 그대로 */
export const formatKey = (combo: string, mac: boolean = isMac()): string => {
  if (!mac || !combo) return combo;
  const parts = combo.split('+').map((p) => p.trim());
  // "Ctrl++" 같은 경우는 없지만, 끝 키가 비면 원문 유지
  const key = parts.pop();
  if (!key) return combo;
  const mods = MAC_MOD_ORDER.filter((m) => parts.includes(m)).map((m) => MAC_MODS[m]);
  if (parts.some((p) => !(p in MAC_MODS))) return combo;
  return mods.join('') + (MAC_KEYS[key] ?? key);
};

/** 끝 키 (F1~F12, 글자·숫자, 이름 있는 키, 기호) */
const KEY_RE = String.raw`(?:F\d{1,2}|Enter|Space|Tab|Delete|Backspace|Esc|Escape|Up|Down|Left|Right|[A-Z0-9]|[\\/.,;\[\]→←↑↓])`;
const COMBO_RE = new RegExp(String.raw`\b(?:(?:Ctrl|Alt|Shift)\+)+${KEY_RE}(?![A-Za-z0-9])`, 'g');
const ARROW_NAME: Record<string, string> = { '→': 'Right', '←': 'Left', '↑': 'Up', '↓': 'Down' };

/**
 * 문장 안의 단축키 표기("선택 행 복제 (Ctrl+D)", "Ctrl+클릭")를 macOS 에서 Mac 기호로 바꾼다. mac 이 아니면 그대로.
 * 키 조합이 아닌 "Ctrl+클릭", "Ctrl+휠" 은 "⌘+클릭" 처럼 수정 키만 바꾼다.
 */
export const formatKeysInText = (text: string, mac: boolean = isMac()): string => {
  if (!mac || !text) return text;
  return text
    .replace(COMBO_RE, (m) => {
      const parts = m.split('+');
      const last = parts[parts.length - 1];
      if (ARROW_NAME[last]) parts[parts.length - 1] = ARROW_NAME[last];
      return formatKey(parts.join('+'), true);
    })
    .replace(/\b(?:(?:Ctrl|Alt|Shift)\+)+/g, (m) => formatKey(m + 'X', true).slice(0, -1) + '+');
};
