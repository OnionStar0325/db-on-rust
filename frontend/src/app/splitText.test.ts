import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EditorDoc } from '../components/Editor';
import type { TabState } from '../tabs/tabs';
import { applyEditorDoc, keepViewState } from '../utils/editorDoc';
import { lazyTextRef, modelText } from '../utils/modelText';
import { focusedPane, panesOf, reconcileLayout, singlePaneLayout } from './paneLayout';
import type { PaneLayout } from './paneLayout';

/** 탭의 Monaco 모델 중 이 테스트가 쓰는 부분. 에디터가 없어져도 탭마다 남는다 */
class FakeModel {
  version = 1;
  undo: string[] = [];
  constructor(public text: string) {}
  getValue = () => this.text;
  getVersionId = () => this.version;
  getValueLength = () => this.text.length;
  getPositionAt = (offset: number) => ({ lineNumber: 1, column: offset + 1 });
  getFullModelRange = () => null;
  set(text: string) {
    this.undo.push(this.text);
    this.text = text;
    this.version++;
  }
}

const monaco = { Selection: class { constructor(public l: number, public anchor: number, public l2: number, public pos: number) {} } };

/**
 * App 의 탭·배치·에디터 상태를 React 없이 흉내 낸다. 분할·창 닫기·탭 닫기 동작, 배치, doc 을 넣는 코드는 실제 것이다.
 * 배치가 바뀌면 모든 창의 에디터를 새로 만든다 (React 도 트리 모양이 바뀌면 그렇게 한다).
 */
const openApp = async (texts: string[]) => {
  const { createTab } = await import('../tabs/tabs');
  const { createTabActions } = await import('./tabActions');
  let tabs: TabState[] = texts.map((sql, i) => ({ ...createTab(`console_${i}`, sql, null), id: `t${i}`, lastUsed: -i }));
  let active = 't0';
  let layout: PaneLayout = singlePaneLayout(tabs.map((x) => x.id), active);
  const sqlRef = lazyTextRef(texts[0]);
  let editorDoc: EditorDoc = { text: texts[0], rev: 0, selection: { offset: 0 } };
  const selectionRef = { current: { offset: 0, selectedText: '' } };
  const paneDocs = new Map<string, EditorDoc>();
  const models = new Map<string, FakeModel>();
  const moved: string[] = [];
  const noop = () => undefined;

  let editors: object[] = [];
  let cursor = { get: () => 0, set: noop as (v: number) => unknown };

  const render = () => {
    editors.forEach(keepViewState);
    editors = [];
    layout = reconcileLayout(layout, tabs.map((x) => x.id), active, (id) => tabs.find((x) => x.id === id)?.lastUsed ?? 0);
    for (const pane of panesOf(layout.root)) {
      const tab = tabs.find((x) => x.id === pane.activeTabId)!;
      let doc = editorDoc;
      if (pane.id !== layout.focusedPaneId) {
        const cached = paneDocs.get(tab.id);
        doc = cached?.text === tab.sql ? cached : { text: tab.sql, rev: 0 };
        paneDocs.set(tab.id, doc);
      }
      const model = models.get(tab.id) ?? new FakeModel(doc.text);
      models.set(tab.id, model);
      let at = 0; // 새로 만든 에디터의 커서는 맨 앞이다
      const editor = {
        getModel: () => model,
        executeEdits: (_: string, [e]: { text: string }[]) => model.set(e.text),
        pushUndoStop: noop, focus: noop, revealPositionInCenterIfOutsideViewport: noop,
        setSelection: (s: { pos: number }) => { at = s.pos - 1; moved.push(tab.id); },
        saveViewState: () => at,
        restoreViewState: (v: number) => (at = v),
      };
      applyEditorDoc(monaco, editor, doc, { current: false });
      editors.push(editor);
      if (pane.id === layout.focusedPaneId) cursor = { get: () => at, set: (v) => (at = v) };
    }
  };
  const act = async (fn: (a: ReturnType<typeof createTabActions>) => unknown) => {
    const actions = createTabActions({
      t: (k: string) => k, message: { confirm: async () => true },
      tabs, setTabs: (v: TabState[] | ((p: TabState[]) => TabState[])) => (tabs = typeof v === 'function' ? v(tabs) : v),
      activeTabId: active, setActiveTabId: (id: string) => (active = id), activeTabIdRef: { current: active },
      layout, setLayout: (l: PaneLayout) => (layout = l),
      sqlRef, selectionRef, replaceSql: (text: string, selection?: EditorDoc['selection']) => {
        sqlRef.current = text;
        editorDoc = { text, rev: editorDoc.rev + 1, selection };
      },
      connections: [], currentConnection: null, currentConnRef: { current: null }, deletedRows: new Set(), fetchInfo: {}, lastRun: {}, pendingRun: {},
      gridActiveRef: {}, runConfirmedRef: {}, tabActionsRef: {}, abortOf: () => null, txRequest: noop, closeCursor: noop, resetGridUndo: noop,
      ...Object.fromEntries(['QueryResult', 'GridContext', 'DirtyCells', 'NewRows', 'DeletedRows', 'SelectedCellData', 'ApplySql', 'ApplyError', 'FetchInfo', 'MultiRun', 'ResultSeq', 'CurrentConnection'].map((k) => [`set${k}`, noop])),
    } as never);
    await fn(actions);
    render();
  };
  render();
  return {
    act, moved, models,
    cursor: () => cursor.get(),
    active: () => active,
    panes: () => panesOf(layout.root),
    /** 포커스 창의 에디터에 입력한다 (Editor 의 내용 변경 알림과 같다) */
    type: (text: string) => {
      const model = models.get(focusedPane(layout).activeTabId)!;
      model.set(model.text + text);
      cursor.set(model.text.length - 1);
      sqlRef.defer(() => modelText(model as never));
    },
    /** 활성 탭의 보이는 글, 실행되는 글, 저장되는 글 */
    texts: () => [models.get(active)!.text, sqlRef.current, tabs.map((x) => (x.id === active ? sqlRef.current : x.sql))[tabs.findIndex((x) => x.id === active)]],
  };
};

beforeEach(() => {
  vi.stubGlobal('window', { addEventListener: () => undefined });
  vi.stubGlobal('document', { activeElement: null });
  vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => undefined, removeItem: () => undefined });
});
afterEach(() => vi.unstubAllGlobals());

const same = (text: string) => [text, text, text];

describe('the editor keeps what was typed when the pane layout changes', () => {
  for (const side of ['right', 'down'] as const) {
    it(`splitting ${side}, splitting again, and typing afterwards`, async () => {
      const app = await openApp(['old']);
      app.type(' new');
      const undo = [...app.models.get('t0')!.undo];
      await app.act((a) => a.splitTab('t0', side));
      expect(app.panes()).toHaveLength(2);
      expect(app.texts()).toEqual(same('old new'));
      // 커서와 실행 취소 기록도 그대로다
      expect(app.cursor()).toBe('old new'.length - 1);
      expect(app.models.get('t0')!.undo).toEqual(undo);
      app.type(' more');
      expect(app.texts()).toEqual(same('old new more'));
      await app.act((a) => a.splitTab('t0', side === 'right' ? 'down' : 'right'));
      expect(app.texts()).toEqual(same('old new more'));
    });
  }

  it('closing the pane, and typing afterwards', async () => {
    const app = await openApp(['a', 'b']);
    await app.act((a) => a.splitTab('t0', 'right'));
    app.type(' new');
    await app.act((a) => a.closePaneOf('t0'));
    expect(app.panes()).toHaveLength(1);
    expect(app.texts()).toEqual(same('a new'));
    expect(app.cursor()).toBe('a new'.length - 1);
    app.type(' more');
    expect(app.texts()).toEqual(same('a new more'));
  });

  it('closing the last tab of another pane', async () => {
    const app = await openApp(['a', 'b']);
    await app.act((a) => a.splitTab('t0', 'right'));
    app.type(' new');
    await app.act((a) => a.closeTab('t1'));
    expect(app.panes()).toHaveLength(1);
    expect(app.texts()).toEqual(same('a new'));
  });

  it('still replaces the text and the cursor when switching tabs', async () => {
    const app = await openApp(['a', 'b']);
    app.type(' new');
    await app.act((a) => a.switchTab('t1'));
    expect(app.texts()).toEqual(same('b'));
    app.moved.length = 0;
    await app.act((a) => a.switchTab('t0'));
    expect(app.texts()).toEqual(same('a new'));
    expect(app.moved).toEqual(['t0']);
  });
});
