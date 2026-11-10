import React, { useRef } from 'react';
import Editor, { OnMount } from '@monaco-editor/react';

interface SqlEditorProps {
  value: string;
  onChange: (value: string) => void;
  primaryColor?: string;
  onRunQuery?: () => void;
  onFormatQuery?: () => void;
}

export const SqlEditor: React.FC<SqlEditorProps> = ({
  value,
  onChange,
  primaryColor = '#3b82f6',
  onRunQuery,
  onFormatQuery,
}) => {
  const editorRef = useRef<any>(null);

  const handleEditorDidMount: OnMount = (editor, monaco) => {
    editorRef.current = editor;

    // F5 또는 Ctrl+Enter 로 쿼리 실행
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter, () => {
      onRunQuery?.();
    });

    // Shift+Alt+F 로 포맷팅
    editor.addCommand(monaco.KeyMod.Shift | monaco.KeyMod.Alt | monaco.KeyCode.KeyF, () => {
      onFormatQuery?.();
    });

    // Monaco 자동완성 프로바이더 등록 (Rust 백엔드와 연동)
    monaco.languages.registerCompletionItemProvider('sql', {
      triggerCharacters: [' ', '.', ':', '$'],
      provideCompletionItems: async (model, position) => {
        const word = model.getWordUntilPosition(position);
        const prefix = word.word;

        try {
          const res = await fetch('/api/autocomplete', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ prefix: prefix || '', limit: 15 }),
          });

          if (res.ok) {
            const items = await res.json();
            const suggestions = items.map((item: any) => ({
              label: item.label,
              kind: item.kind === 'Table' 
                ? monaco.languages.CompletionItemKind.Class 
                : item.kind === 'Column'
                ? monaco.languages.CompletionItemKind.Field
                : monaco.languages.CompletionItemKind.Keyword,
              detail: item.detail,
              insertText: item.insert_text || item.label,
            }));

            return { suggestions };
          }
        } catch {
          // fetch 실패 시 기본 제안 없음
        }

        return { suggestions: [] };
      },
    });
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
        }}
      />
    </div>
  );
};
