import { beforeEach, describe, expect, it, vi } from 'vitest';
import { renderToStaticMarkup } from 'react-dom/server';
import type { SelectedCell } from '../types';

const STORAGE_KEY = 'dbms.settings.v1';
const stored = new Map<string, string>();
vi.stubGlobal('localStorage', { getItem: (k: string) => stored.get(k) ?? null, setItem: (k: string, v: string) => stored.set(k, v) });
vi.stubGlobal('window', { addEventListener: () => {} });

const { RightPanel } = await import('./RightPanel');
const { SettingsProvider } = await import('../settings');
const { I18nProvider } = await import('../i18n');
const { gridGotoTarget, recordToJsonLines } = await import('../utils/recordJson');

const cell: SelectedCell = {
  colName: 'url',
  value: { type: 'Text', value: 'https://example.com/a' },
  record: [
    { name: 'id', value: { type: 'Int', value: 1 } },
    { name: 'url', value: { type: 'Text', value: 'https://example.com/a' } },
  ],
};

const render = () =>
  renderToStaticMarkup(
    <I18nProvider>
      <SettingsProvider>
        <RightPanel isOpen onToggle={() => {}} selectedCellData={cell} applySql={null} applyError={null} onExecuteApply={() => {}} />
      </SettingsProvider>
    </I18nProvider>,
  );
const tag = (html: string, testid: string) => html.match(new RegExp(`<[^>]*data-testid="${testid}"[^>]*>`))?.[0] ?? '';

describe('JSON View options', () => {
  beforeEach(() => {
    stored.clear();
    stored.set('dbms.lang', 'ko');
  });

  it('starts without wrapping and with grid sync on, also for settings saved before the options existed', () => {
    for (const saved of [null, { editor: { treeByGroup: true } }]) {
      if (saved) stored.set(STORAGE_KEY, JSON.stringify(saved));
      const html = render();
      expect(tag(html, 'json-wrap')).not.toContain('checked');
      expect(html).toContain('whitespace-pre px-3');
      expect(html).not.toContain('whitespace-pre-wrap');
      expect(tag(html, 'json-sync-grid')).toContain('aria-pressed="true"');
    }
  });

  it('restores the saved options', () => {
    stored.set(STORAGE_KEY, JSON.stringify({ editor: { jsonWrap: true, jsonSyncGrid: false } }));
    const html = render();
    expect(tag(html, 'json-wrap')).toContain('checked');
    expect(html).toContain('whitespace-pre-wrap [overflow-wrap:anywhere]');
    expect(html).not.toContain('whitespace-pre px-3');
    expect(tag(html, 'json-sync-grid')).toContain('aria-pressed="false"');
  });

  it('labels the controls in both languages', () => {
    expect(tag(render(), 'json-sync-grid')).toContain('aria-label="그리드와 동기화"');
    stored.set('dbms.lang', 'en');
    const html = render();
    expect(tag(html, 'json-sync-grid')).toContain('aria-label="Sync with grid"');
    expect(html).toContain('>Wrap</span>');
  });
});

describe('gridGotoTarget', () => {
  const lines = recordToJsonLines(cell.record, 'url');

  it('moves the grid to the column of the clicked line only while sync is on', () => {
    expect(gridGotoTarget(lines[2], cell.record, true)).toEqual({ col: 1, name: 'url' });
    expect(gridGotoTarget(lines[2], cell.record, false)).toBeNull();
  });

  it('ignores the outer braces', () => {
    expect(gridGotoTarget(lines[0], cell.record, true)).toBeNull();
  });
});
