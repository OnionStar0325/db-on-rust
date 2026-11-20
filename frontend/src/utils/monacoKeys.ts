import { parseKeybinding } from '../settings/keymap';

/**
 * 앱 단축키(설정 > 키맵)와 같은 키에 묶인 Monaco 기본 단축키를 해제한다.
 * 예: Ctrl+Y(앱: 줄 삭제)에 묶인 Monaco 다시 실행, Ctrl+D(앱: 줄 복제)에 묶인 다음 항목 선택 추가.
 *
 * - 해제 규칙(`-명령`)은 모든 에디터에 함께 적용되므로 키맵이 같으면 한 번만 만든다.
 * - 키맵이 바뀌면 이전 해제를 되돌리고(dispose) 새 키맵으로 다시 찾는다. 앱 단축키에서 빠진 키는 Monaco 기본 동작이 돌아온다.
 * - 앱 동작(`dbms.*`, addCommand 로 등록한 `DYNAMIC_*`)은 건드리지 않는다. 여러 키를 이어 누르는 chord 단축키는 앱 키맵에 없으므로 보지 않는다.
 */
let applied: { signature: string; dispose: () => void; released: string[] } | null = null;

/** 'Ctrl+Alt+Shift+E' / 'ctrl+shift+alt+e' 를 같은 문자열로 (수정 키 정렬, 소문자) */
const normalize = (combo: string): string => {
  const parts = combo.toLowerCase().split('+').map((p) => p.trim()).filter(Boolean);
  const key = parts.pop() ?? '';
  const mods = parts.map((m) => (m === 'cmd' || m === 'meta' ? 'ctrl' : m)).sort();
  // Monaco 라벨의 방향키·특수키 이름을 앱 키맵 이름으로
  const named: Record<string, string> = { uparrow: 'up', downarrow: 'down', leftarrow: 'left', rightarrow: 'right', escape: 'esc' };
  return [...mods, named[key] ?? key].join('+');
};

/** 해제한 Monaco 명령 목록 (키맵이 그대로면 이전 결과) */
export function releaseConflictingMonacoKeys(monaco: any, editor: any, keymap: Record<string, string>): string[] {
  const signature = JSON.stringify(keymap);
  if (applied?.signature === signature) return applied.released;
  applied?.dispose();
  applied = null;

  const service = editor?._standaloneKeybindingService;
  const items: any[] = service?.getKeybindings?.() ?? [];
  const wanted = new Map<string, string>();
  for (const combo of Object.values(keymap)) if (combo) wanted.set(normalize(combo), combo);

  const rules: { keybinding: number; command: string }[] = [];
  const seen = new Set<string>();
  for (const item of items) {
    const command: string | null = item?.command ?? null;
    // 앱이 등록한 동작(addAction: dbms.*, addCommand: DYNAMIC_*)은 해제하지 않는다
    if (!command || command.startsWith('-') || command.startsWith('dbms.') || command.startsWith('DYNAMIC_')) continue;
    const label: string | null = item.resolvedKeybinding?.getUserSettingsLabel?.() ?? null;
    if (!label || label.includes(' ')) continue; // chord 는 보지 않는다
    const combo = wanted.get(normalize(label));
    if (!combo) continue;
    const keybinding = parseKeybinding(monaco, combo);
    if (keybinding === null || seen.has(`${command}|${keybinding}`)) continue;
    seen.add(`${command}|${keybinding}`);
    rules.push({ keybinding, command: `-${command}` });
  }
  const disposable = rules.length > 0 ? monaco.editor.addKeybindingRules(rules) : null;
  const released = rules.map((r) => `${r.command.slice(1)} (${Object.values(keymap).find((c) => parseKeybinding(monaco, c) === r.keybinding) ?? ''})`);
  applied = { signature, dispose: () => disposable?.dispose?.(), released };
  // 확인용 (개발자 도구에서 볼 수 있게)
  (window as any).__dbtoolReleasedMonacoKeys = released;
  return released;
}
