import React, { useEffect, useRef, useState } from 'react';
import Editor, { OnMount } from '@monaco-editor/react';
import { dbKindFromUrl } from '../utils/dbKind';
import { useI18n } from '../i18n';
import { ActionId, useSettings } from '../settings';
import { ACTION_IDS, parseKeybinding } from '../settings/keymap';
import { toMonacoSnippet } from '../settings/liveTemplate';
import { statementAtOffset } from '../utils/sqlStatements';

export interface SelectionInfo {
  /** 커서의 문서 오프셋 */
  offset: number;
  /** 선택된 텍스트 (선택 없으면 빈 문자열) */
  selectedText: string;
}

interface SqlEditorProps {
  value: string;
  onChange: (value: string) => void;
  primaryColor?: string;
  /** 구문/스키마 검사에 사용할 접속 URL */
  connectionUrl?: string;
  /** 단축키/메뉴 액션 */
  onAction: (action: ActionId) => void;
  onSelectionChange: (info: SelectionInfo) => void;
}

export const SqlEditor: React.FC<SqlEditorProps> = ({
  value,
  onChange,
  primaryColor = '#3b82f6',
  connectionUrl,
  onAction,
  onSelectionChange,
}) => {
  const { t } = useI18n();
  const { settings } = useSettings();
  const editorRef = useRef<any>(null);
  const monacoRef = useRef<any>(null);
  const [ready, setReady] = useState(false);

  // 최신 콜백/라벨을 ref 로 유지 (Monaco 액션은 한 번 등록되므로)
  const onActionRef = useRef(onAction);
  onActionRef.current = onAction;
  const onSelectionRef = useRef(onSelectionChange);
  onSelectionRef.current = onSelectionChange;
  const tRef = useRef(t);
  tRef.current = t;
  const connectionUrlRef = useRef(connectionUrl);
  connectionUrlRef.current = connectionUrl;

  // ---- 입력이 멈추면(400ms) 서버에서 구문/스키마 검사 → 붉은 구불선 마커
  useEffect(() => {
    if (!ready) return;
    const monaco = monacoRef.current;
    const model = editorRef.current?.getModel();
    if (!monaco || !model) return;

    const controller = new AbortController();
    const timer = setTimeout(async () => {
      try {
        const res = await fetch('/api/sql/validate', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            sql: value,
            kind: connectionUrl ? dbKindFromUrl(connectionUrl) : 'custom',
            connection_url: connectionUrl ?? null,
          }),
          signal: controller.signal,
        });
        if (!res.ok) return;
        const data: { markers: { line: number; start_col: number; end_col: number; message: string }[] } =
          await res.json();
        monaco.editor.setModelMarkers(
          model,
          'sql-validator',
          data.markers.map((m) => ({
            severity: monaco.MarkerSeverity.Error, // 붉은 구불선
            message: m.message,
            startLineNumber: m.line,
            startColumn: m.start_col,
            endLineNumber: m.line,
            endColumn: Math.max(m.end_col, m.start_col + 1),
          })),
        );
      } catch {
        // 취소/네트워크 오류: 기존 마커 유지
      }
    }, 400);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [value, connectionUrl, ready]);

  // ---- 키맵: 설정이 바뀔 때마다 액션 재등록
  useEffect(() => {
    if (!ready) return;
    const monaco = monacoRef.current;
    const editor = editorRef.current;
    const disposables: { dispose: () => void }[] = [];

    const builtin: Partial<Record<ActionId, () => void>> = {
      duplicateLine: () => editor.trigger('keymap', 'editor.action.copyLinesDownAction', null),
      deleteLine: () => editor.trigger('keymap', 'editor.action.deleteLines', null),
    };

    for (const id of ACTION_IDS) {
      const combo = settings.keymap[id];
      const binding = combo ? parseKeybinding(monaco, combo) : null;
      disposables.push(
        editor.addAction({
          id: `dbms.${id}`,
          label: tRef.current(`keymap.action.${id}` as any),
          keybindings: binding !== null ? [binding] : [],
          run: () => (builtin[id] ? builtin[id]!() : onActionRef.current(id)),
        }),
      );
    }
    return () => disposables.forEach((d) => d.dispose());
  }, [ready, settings.keymap]);

  // ---- 라이브 템플릿: 약어 입력 후 Tab 으로 확장 (tabCompletion: onlySnippets)
  useEffect(() => {
    if (!ready) return;
    const monaco = monacoRef.current;

    const provider = monaco.languages.registerCompletionItemProvider('sql', {
      provideCompletionItems: (model: any, position: any) => {
        const word = model.getWordUntilPosition(position);
        const range = {
          startLineNumber: position.lineNumber,
          endLineNumber: position.lineNumber,
          startColumn: word.startColumn,
          endColumn: word.endColumn,
        };
        return {
          suggestions: settings.templates
            .filter((tpl) => tpl.enabled && tpl.abbr.trim())
            .map((tpl) => ({
              label: tpl.abbr,
              kind: monaco.languages.CompletionItemKind.Snippet,
              detail: tpl.description,
              documentation: { value: '```sql\n' + tpl.text.replace(/\$(\w+)\$/g, (_m, n) => (n === 'END' ? '' : `<${n}>`)) + '\n```' },
              insertText: toMonacoSnippet(tpl.text),
              insertTextRules: monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet,
              sortText: '0' + tpl.abbr,
              filterText: tpl.abbr,
              range,
            })),
        };
      },
    });
    return () => provider.dispose();
  }, [ready, settings.templates]);

  // ---- 백엔드 자동완성: 스키마 캐시 기반, 커서 문맥(FROM 뒤 / alias. / 컬럼 자리)에 맞는 후보
  useEffect(() => {
    if (!ready) return;
    const monaco = monacoRef.current;
    const K = monaco.languages.CompletionItemKind;
    const kindMap: Record<string, number> = {
      Table: K.Class,
      View: K.Interface,
      Column: K.Field,
      Schema: K.Module,
      Database: K.Module,
      Function: K.Function,
      Keyword: K.Keyword,
    };

    const provider = monaco.languages.registerCompletionItemProvider('sql', {
      triggerCharacters: ['.', ' '],
      provideCompletionItems: async (model: any, position: any) => {
        const word = model.getWordUntilPosition(position);
        const range = {
          startLineNumber: position.lineNumber,
          endLineNumber: position.lineNumber,
          startColumn: word.startColumn,
          endColumn: word.endColumn,
        };

        // 커서가 있는 문장만 서버로 보낸다 (스크립트 전체를 보내지 않음)
        const full: string = model.getValue();
        const cursor: number = model.getOffsetAt(position);
        const stmt = statementAtOffset(full, cursor);
        const inside = stmt && cursor >= stmt.start && cursor <= stmt.end + 1;
        const sql = inside ? stmt!.text : full;
        const relative = inside ? cursor - stmt!.start : cursor;
        // 서버는 유니코드 문자 단위 오프셋을 쓴다 (UTF-16 코드 유닛 → 문자 수)
        const offset = Array.from(sql.slice(0, relative)).length;

        const url = connectionUrlRef.current;
        try {
          const res = await fetch('/api/autocomplete', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
              kind: url ? dbKindFromUrl(url) : 'custom',
              connection_url: url ?? null,
              sql,
              offset,
              limit: 300,
            }),
          });
          if (!res.ok) return { suggestions: [] };
          const items: { label: string; kind: string; detail?: string; insert_text?: string; sort: string }[] = await res.json();

          return {
            suggestions: items.map((item) => {
              const isFunction = item.kind === 'Function';
              const isSchema = item.kind === 'Schema';
              return {
                label: item.label,
                kind: kindMap[item.kind] ?? K.Text,
                detail: item.detail ?? undefined,
                insertText: item.insert_text ?? item.label,
                insertTextRules: isFunction ? monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet : undefined,
                sortText: item.sort,
                filterText: item.label,
                range,
                // `HR.` / `e.` 를 넣은 뒤 이어서 후보를 다시 연다
                command: isSchema ? { id: 'editor.action.triggerSuggest', title: '' } : undefined,
              };
            }),
          };
        } catch {
          return { suggestions: [] };
        }
      },
    });
    return () => provider.dispose();
  }, [ready]);

  const handleEditorDidMount: OnMount = (editor, monaco) => {
    editorRef.current = editor;
    monacoRef.current = monaco;

    editor.onDidChangeCursorSelection((e) => {
      const model = editor.getModel();
      if (!model) return;
      onSelectionRef.current({
        offset: model.getOffsetAt(e.selection.getPosition()),
        selectedText: e.selection.isEmpty() ? '' : model.getValueInRange(e.selection),
      });
    });

    setReady(true);
  };

  return (
    <div
      className="relative flex-1 h-full w-full border-t border-slate-700 overflow-hidden"
      style={{
        boxShadow: `inset 0 2px 8px -2px ${primaryColor}40`,
      }}
    >
      <Editor
        height="100%"
        defaultLanguage="sql"
        theme="vs-dark"
        value={value}
        onChange={(val) => onChange(val || '')}
        onMount={handleEditorDidMount}
        options={{
          minimap: { enabled: false },
          fontSize: 13,
          fontFamily: "'JetBrains Mono', 'Fira Code', Consolas, monospace",
          lineNumbers: 'on',
          scrollBeyondLastLine: false,
          automaticLayout: true,
          tabSize: 2,
          wordWrap: 'on',
          padding: { top: 8 },
          tabCompletion: 'onlySnippets',
          snippetSuggestions: 'top',
          quickSuggestions: true,
        }}
      />
    </div>
  );
};
