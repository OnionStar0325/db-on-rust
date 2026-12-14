import { describe, expect, it } from 'vitest';
import { DEFAULT_KEYMAP, MAC_KEYMAP, defaultKeymap, migrateKeymapForMac } from './defaults';
import { ACTION_IDS, comboFromEvent, parseKeybinding } from './keymap';
import { formatKey } from '../utils/keyLabel';

describe('defaultKeymap', () => {
  it('keeps the shared defaults outside macOS', () => {
    expect(defaultKeymap(false)).toEqual(DEFAULT_KEYMAP);
  });

  it('uses the macOS keys on macOS', () => {
    const mac = defaultKeymap(true);
    expect(mac.quickDefinition).toBe('Alt+Space');
    expect(mac.compareQueries).toBe('Ctrl+Alt+Shift+D');
    expect(mac.closeTab).toBe('Ctrl+W');
    expect(mac.expandSelection).toBe('');
    expect(mac.cancel).toBe('Ctrl+.');
    expect(mac.queryHistory).toBe('Ctrl+Alt+Y');
    expect(mac.run).toBe(DEFAULT_KEYMAP.run);
  });

  it('gives every action its own key on macOS', () => {
    const mac = defaultKeymap(true);
    const used = ACTION_IDS.map((id) => mac[id]).filter(Boolean);
    expect(new Set(used).size).toBe(used.length);
  });

  it('shows the macOS keys with Mac symbols', () => {
    expect(formatKey(MAC_KEYMAP.quickDefinition!, true)).toBe('⌥Space');
    expect(formatKey(MAC_KEYMAP.cancel!, true)).toBe('⌘.');
    expect(formatKey(MAC_KEYMAP.compareQueries!, true)).toBe('⌥⇧⌘D');
  });
});

describe('migrateKeymapForMac', () => {
  it('moves keys still at the old default to the macOS keys', () => {
    expect(migrateKeymapForMac({ ...DEFAULT_KEYMAP })).toEqual(defaultKeymap(true));
  });

  it('keeps keys the user changed', () => {
    const next = migrateKeymapForMac({ ...DEFAULT_KEYMAP, quickDefinition: 'Ctrl+Shift+Q', expandSelection: 'Alt+Up' });
    expect(next.quickDefinition).toBe('Ctrl+Shift+Q');
    expect(next.expandSelection).toBe('Alt+Up');
    expect(next.closeTab).toBe('Ctrl+W');
  });

  it('does not take a key another action already uses', () => {
    const next = migrateKeymapForMac({ ...DEFAULT_KEYMAP, format: 'Ctrl+.' });
    expect(next.cancel).toBe(DEFAULT_KEYMAP.cancel);
    expect(next.format).toBe('Ctrl+.');
  });
});

describe('newTerminal key', () => {
  it("binds Ctrl+' on every platform and reads it from a key event", () => {
    expect(defaultKeymap(false).newTerminal).toBe("Ctrl+'");
    expect(defaultKeymap(true).newTerminal).toBe("Ctrl+'");
    expect(comboFromEvent({ code: 'Quote', ctrlKey: true, metaKey: false, altKey: false, shiftKey: false })).toBe("Ctrl+'");
    // macOS: ⌘' (앱의 Ctrl 은 macOS 에서 Cmd)
    expect(comboFromEvent({ code: 'Quote', ctrlKey: false, metaKey: true, altKey: false, shiftKey: false })).toBe("Ctrl+'");
    expect(formatKey("Ctrl+'", true)).toBe("⌘'");
  });

  it('turns into a Monaco key binding', () => {
    const monaco = { KeyCode: { Quote: 85 }, KeyMod: { CtrlCmd: 2048, Shift: 1024, Alt: 512 } };
    expect(parseKeybinding(monaco, "Ctrl+'")).toBe(2048 | 85);
  });
});
