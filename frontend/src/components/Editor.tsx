import React, { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import Editor, { BeforeMount, OnMount, loader } from '@monaco-editor/react';
import '../monacoSetup';
import { dbKindFromUrl } from '../utils/dbKind';
import { useI18n } from '../i18n';
import { ActionId, useSettings } from '../settings';
import { ACTION_IDS, parseKeybinding } from '../settings/keymap';
import { EDITOR_FONT_FAMILY, EDITOR_FONT_MAX, EDITOR_FONT_MIN, EDITOR_FONT_SIZE } from '../settings/defaults';
import { releaseConflictingMonacoKeys } from '../utils/monacoKeys';
import { toMonacoSnippet } from '../settings/liveTemplate';
import { registerSqlLanguage, routineExcludeFor, SQL_LANGUAGE_IDS, sqlLanguageFor } from './sqlLanguage';
import { builtinHover, formBeside, HelpContext, openDetailsForBuiltins, registerSignatureHelp, resolveBuiltin } from './builtinHelp';
import { loadBuiltins } from '../utils/sqlBuiltins';
import { plainQQuotes } from '../utils/qQuote';
import { splitOptionsFor, statementAtOffset } from '../utils/sqlStatements';
import { CursorObject, cursorObjectAt, isDatepartAt } from '../utils/cursorObject';
import { nameOccurrences, nextOccurrence } from '../utils/sqlOccurrences';
import { expandSelection } from '../utils/sqlExpandSelection';
import { postJson } from '../utils/api';
import { updateLargeMode } from '../utils/largeModel';
import { dropModelText, modelText, modelTextIs } from '../utils/modelText';
import { limitSuggestWidth, SUGGEST_MAX_WIDTH_RATIO } from '../utils/suggestWidth';
import { stackPopups } from '../utils/stackPopups';
import { installSuggestKeyIcons, KeyInfo, registerKeyInfo } from '../utils/suggestKeyIcons';
import { AliasDef, findAliases, nameAt, resolveAlias, routineRefAt, tableRefAt } from '../utils/sqlAliases';
import { isMac } from '../utils/keyLabel';
import { QuickAnchor, QuickViewContent, QuickViewWindow } from './QuickView';
import { localizeCheck, localizeServerNote } from '../utils/serverNotes';

/** 에디터마다 다른 자동 완성 선택 명령 id 를 만들기 위한 번호 */
let acceptCommandSeq = 0;

/** 자동 완성 후보 상한 (서버가 정렬한 뒤 이 개수에서 자른다) */
const COMPLETION_LIMIT = 300;

/**
 * 자동 완성·호버 같은 떠 있는 위젯을 그릴 body 직속 노드 (모든 에디터가 함께 쓴다).
 * 에디터 영역(overflow: hidden) 안에 두면 아래쪽 결과 그리드에 가려지므로 밖으로 꺼내 위에 표시한다.
 * monaco-editor 클래스가 있어야 테마 색(CSS 변수)과 위젯 스타일이 적용된다.
 */
let overflowWidgetsNode: HTMLDivElement | null = null;
const getOverflowWidgetsNode = (): HTMLDivElement => {
  if (!overflowWidgetsNode) {
    overflowWidgetsNode = document.createElement('div');
    overflowWidgetsNode.className = 'monaco-editor';
    // 결과 그리드보다 위, 컨텍스트 메뉴(z 90)·모달보다 아래
    overflowWidgetsNode.style.cssText = 'position:absolute;top:0;left:0;width:0;height:0;z-index:60;';
    document.body.appendChild(overflowWidgetsNode);
  }
  return overflowWidgetsNode;
};

/**
 * 에디터 탭의 Monaco 모델 경로. 탭마다 모델을 따로 두어 실행 취소/다시 실행 기록과 화면 상태가 탭별로 남는다.
 * (한 모델의 내용을 탭 전환 때 바꿔 끼우면 다른 탭에서 한 편집까지 되돌려진다)
 */
const TAB_MODEL_PREFIX = 'inmemory://tab/';
export const tabModelPath = (tabId: string) => `${TAB_MODEL_PREFIX}${encodeURIComponent(tabId)}.sql`;

/** 닫힌 탭의 모델을 버린다 (liveTabIds: 열려 있는 탭). 에디터에 붙어 있는 모델은 남긴다 */
export const disposeClosedTabModels = (liveTabIds: string[]) => {
  const monaco = loader.__getMonacoInstance();
  if (!monaco) return;
  const keep = new Set(liveTabIds.map((id) => monaco.Uri.parse(tabModelPath(id)).toString()));
  const attached = new Set(monaco.editor.getEditors().map((e: any) => e.getModel()));
  for (const model of monaco.editor.getModels()) {
    const uri = model.uri.toString();
    if (uri.startsWith(TAB_MODEL_PREFIX) && !keep.has(uri) && !attached.has(model)) model.dispose();
  }
};

export interface SelectionInfo {
  /** 커서의 문서 오프셋 */
  offset: number;
  /** 선택된 텍스트 (선택 없으면 빈 문자열) */
  selectedText: string;
  /** 선택 영역의 문서 오프셋 [start, end). 저장된 탭에서 복원한 값에는 없을 수 있다 */
  start?: number;
  end?: number;
}

/**
 * 바깥에서 교체할 에디터 내용.
 * edit 가 있으면 전체가 아니라 그 범위만 바꾼다 (선택 영역 포맷팅). 나머지 내용·스크롤·실행 취소 기록이 유지된다.
 */
export interface EditorDoc {
  text: string;
  rev: number;
  edit?: { start: number; end: number; text: string };
  /** 교체한 뒤 되돌릴 커서/선택 (탭 전환: 그 탭에서 마지막으로 있던 위치). 문서 오프셋 */
  selection?: { offset: number; start?: number; end?: number };
}

/** 에디터에서 내용이 바뀌었다는 알림. 전체 텍스트는 필요할 때 read 로 만든다 (큰 문서에서 키 입력마다 복사하지 않게) */
export interface EditorChange {
  length: number;
  read: () => string;
}

/** 이보다 긴 문서는 구문/스키마 검사를 요청하지 않는다 (서버의 요청 본문 한도 2MB 를 넘어 항상 거절된다) */
const VALIDATE_MAX_CHARS = 2_000_000;

interface SqlEditorProps {
  /**
   * 바깥에서 내용을 교체할 때만 rev 가 바뀐다 (탭 전환, 포맷 등).
   * 입력 내용은 에디터(Monaco 모델)가 직접 보관하고 onChange 로만 알린다 — 키 입력마다 상위가 리렌더되지 않도록.
   */
  doc: EditorDoc;
  /** 에디터 탭 id (탭별 Monaco 모델: 실행 취소/다시 실행 기록이 탭마다 따로 남는다). 없으면 모델 하나를 함께 쓴다 */
  modelKey?: string;
  onChange: (change: EditorChange) => void;
  primaryColor?: string;
  /** 구문/스키마 검사에 사용할 접속 URL */
  connectionUrl?: string;
  /** 접속 ID (같은 URL 의 접속이 여럿일 때 서버가 그 접속의 캐시 설정을 쓰도록) */
  connectionId?: string;
  /** 바뀌면 다시 검사한다 (접속의 검사 옵션 등) */
  validateKey?: string;
  /** 단축키/메뉴 액션 */
  onAction: (action: ActionId) => void;
  onSelectionChange: (info: SelectionInfo) => void;
  /** FROM/JOIN/UPDATE/INTO 자리의 테이블 이름(별칭 아님) Ctrl+클릭: 테이블 정의 탭을 연다 */
  onOpenTable?: (ref: { schema: string | null; name: string }) => void;
  /** Ctrl+클릭한 프로시저/함수 호출 이름 (정의를 새 탭에 연다) */
  onOpenRoutine?: (ref: { schema: string | null; name: string }) => void;
  /** 커서가 가리키는 오브젝트 (테이블·컬럼·프로시저/함수, 없으면 null). 사이드바 트리 동기화용. 커서가 멈춘 뒤에 알린다 */
  onCursorObject?: (obj: CursorObject | null) => void;
  /** 실행 오류 마킹: 실패한 문장의 문서 오프셋과 오류 메시지 */
  errorMarks?: { offset: number; message: string }[] | null;
  /** 실행 표시: 실행 중(회전)/완료(녹색)인 문장의 문서 오프셋 */
  runMarks?: { offset: number; state: 'running' | 'done' }[] | null;
  /** 컬럼(열) 블록 선택 모드 활성화 여부 */
  columnMode?: boolean;
}

export const SqlEditor: React.FC<SqlEditorProps> = ({
  doc,
  modelKey,
  onChange,
  primaryColor,
  connectionUrl,
  connectionId,
  validateKey,
  onAction,
  onSelectionChange,
  onOpenTable,
  onOpenRoutine,
  onCursorObject,
  errorMarks = null,
  runMarks = null,
  columnMode = false,
}) => {
  const { t, lang } = useI18n();
  const { settings, setEditor } = useSettings();
  const hostRef = useRef<HTMLDivElement>(null);
  // Ctrl+휠로 바꾼 글꼴 크기를 잠깐 보여 준다
  const [zoomHint, setZoomHint] = useState<number | null>(null);
  // 큰 문서로 바뀌어 구문 색 등을 껐다는 안내를 잠깐 보여 준다
  const [largeHint, setLargeHint] = useState(false);
  const fontSize = Math.min(EDITOR_FONT_MAX, Math.max(EDITOR_FONT_MIN, settings.editor.fontSize || EDITOR_FONT_SIZE));
  const settingsRef = useRef(settings.editor);
  settingsRef.current = settings.editor;
  const editorRef = useRef<any>(null);
  const monacoRef = useRef<any>(null);
  const [ready, setReady] = useState(false);

  // 최신 콜백/라벨을 ref 로 유지 (Monaco 액션은 한 번 등록되므로)
  const onActionRef = useRef(onAction);
  onActionRef.current = onAction;
  const onSelectionRef = useRef(onSelectionChange);
  onSelectionRef.current = onSelectionChange;
  const onOpenTableRef = useRef(onOpenTable);
  onOpenTableRef.current = onOpenTable;
  const onOpenRoutineRef = useRef(onOpenRoutine);
  onOpenRoutineRef.current = onOpenRoutine;
  const onCursorObjectRef = useRef(onCursorObject);
  onCursorObjectRef.current = onCursorObject;
  const tRef = useRef(t);
  tRef.current = t;
  const langRef = useRef(lang);
  langRef.current = lang;
  const connectionUrlRef = useRef(connectionUrl);
  connectionUrlRef.current = connectionUrl;
  const connectionIdRef = useRef(connectionId);
  connectionIdRef.current = connectionId;
  /** 이 탭이 접속한 DBMS (글자 색과 내장 함수) */
  const dbKind = connectionUrl ? dbKindFromUrl(connectionUrl) : 'custom';
  /** 내장 함수 도움말이 읽는 지금 값 */
  const helpRef = useRef<HelpContext>({
    kind: () => (connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom'),
    lang: () => langRef.current,
    t: () => tRef.current,
  });
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  // Ctrl+Q 정의 보기 창 (Quick View): 연 위치, 읽는 중 여부, 내용. 다른 곳 클릭이나 Esc 로만 닫힌다
  // id 는 열 때마다 바뀐다 (다시 열면 옮긴 위치를 버리고 커서 줄에 연다)
  const [quick, setQuick] = useState<{ id: number; pos: { lineNumber: number; column: number }; loading: boolean; content: QuickViewContent | null } | null>(null);
  // 창의 DOM 노드 (창 밖 클릭 판정)
  const [quickNode, setQuickNode] = useState<HTMLDivElement | null>(null);
  // 에디터를 스크롤하면 바뀐다 (옮기지 않은 창이 커서 줄을 따라가게)
  const [quickScroll, setQuickScroll] = useState(0);
  // 위치의 정의를 읽는 함수 (정의/호버 제공자와 같은 효과 안에서 만든다)
  const quickDescribeRef = useRef<((model: any, position: any) => Promise<QuickViewContent>) | null>(null);
  // 마지막으로 연 요청 번호 (늦게 온 이전 응답은 버린다)
  const quickSeq = useRef(0);
  /** 선택 영역 넓히기 단계 (좁히기에서 되돌린다) */
  const expandStack = useRef<{ start: number; end: number }[]>([]);
  // 바깥 교체(doc.rev)를 반영하는 중에는 onChange 를 상위로 올리지 않는다
  const applyingExternal = useRef(false);

  // ---- 입력이 멈추면(400ms) 서버에서 구문/스키마 검사 → 붉은 구불선 마커
  // 내용 변경은 모델 이벤트로 감지한다 (value prop 에 의존하지 않음)
  const validateTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const validateAbort = useRef<AbortController | null>(null);
  const cancelValidate = () => {
    if (validateTimer.current) clearTimeout(validateTimer.current);
    validateTimer.current = null;
    validateAbort.current?.abort();
    validateAbort.current = null;
  };
  const scheduleValidate = () => {
    cancelValidate();
    const monaco = monacoRef.current;
    const model = editorRef.current?.getModel();
    if (!monaco || !model) return;
    if (model.getValueLength() > VALIDATE_MAX_CHARS) {
      // 줄이기 전 내용으로 받은 표시가 엉뚱한 자리에 남지 않게 지운다
      monaco.editor.setModelMarkers(model, 'sql-validator', []);
      return;
    }

    validateTimer.current = setTimeout(async () => {
      validateTimer.current = null;
      const controller = new AbortController();
      validateAbort.current = controller;
      const url = connectionUrlRef.current;
      try {
        const res = await postJson(
          '/api/sql/validate',
          { sql: modelText(model), kind: url ? dbKindFromUrl(url) : 'custom', connection_url: url ?? null, connection_id: connectionIdRef.current },
          controller.signal,
        );
        if (!res.ok) return;
        const data: { markers: { line: number; start_col: number; end_col: number; message: string; severity?: 'warning' }[] } =
          await res.json();
        monaco.editor.setModelMarkers(
          model,
          'sql-validator',
          data.markers.map((m) => ({
            // 붉은 구불선 (경고는 노란 구불선: SQL Server NOLOCK 검사)
            severity: m.severity === 'warning' ? monaco.MarkerSeverity.Warning : monaco.MarkerSeverity.Error,
            message: localizeCheck(m.message, tRef.current),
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
  };
  const scheduleValidateRef = useRef(scheduleValidate);
  scheduleValidateRef.current = scheduleValidate;

  // 접속이 바뀌거나 에디터가 준비되면 다시 검사
  useEffect(() => {
    if (!ready) return;
    scheduleValidateRef.current();
  }, [connectionUrl, connectionId, validateKey, ready]);

  useEffect(() => () => cancelValidate(), []);

  // ---- 바깥에서 내용 교체 (탭 전환, 포맷, 빠른 조회). 실행 취소 기록이 남도록 executeEdits 로 바꾼다
  useEffect(() => {
    if (!ready) return;
    const editor = editorRef.current;
    const model = editor?.getModel();
    if (!model) return;
    // 탭 전환: 그 탭에서 마지막으로 있던 커서/선택으로 되돌리고 화면에 보이게 한다 (내용이 같아도)
    const restoreSelection = () => {
      const sel = doc.selection;
      if (!sel) return;
      const len = model.getValueLength();
      const clamp = (n: number | undefined, d: number) => Math.max(0, Math.min(len, n ?? d));
      const pos = clamp(sel.offset, 0);
      const start = clamp(sel.start, pos);
      const end = clamp(sel.end, pos);
      // 커서가 선택의 앞에 있으면 끝을 고정점으로 (위로 넓힌 선택)
      const anchor = start === end ? pos : pos === start ? end : start;
      const a = model.getPositionAt(anchor);
      const p = model.getPositionAt(pos);
      editor.setSelection(new monacoRef.current.Selection(a.lineNumber, a.column, p.lineNumber, p.column));
      editor.revealPositionInCenterIfOutsideViewport(p);
      // 사이드바·팔레트로 탭을 바꿨으면 그 위치에서 바로 이어서 입력하도록 포커스를 준다.
      // 다른 입력 칸(검색창 등)에 입력 중이면 가져오지 않는다
      const active = document.activeElement as HTMLElement | null;
      const typingElsewhere = !!active && !active.closest('.monaco-editor') && (/^(INPUT|TEXTAREA|SELECT)$/.test(active.tagName) || active.isContentEditable);
      if (!typingElsewhere) editor.focus();
    };
    if (modelTextIs(model, doc.text)) {
      restoreSelection();
      return;
    }
    applyingExternal.current = true;
    try {
      const { edit } = doc;
      if (edit && edit.end <= model.getValueLength()) {
        const from = model.getPositionAt(edit.start);
        const until = model.getPositionAt(edit.end);
        const range = new monacoRef.current.Range(from.lineNumber, from.column, until.lineNumber, until.column);
        editor.pushUndoStop();
        editor.executeEdits('external', [{ range, text: edit.text, forceMoveMarkers: true }]);
        editor.pushUndoStop();
        // 바뀐 영역을 다시 선택해 두어 연속 포맷/실행이 같은 범위에 적용되게 한다
        const to = model.getPositionAt(edit.start + edit.text.length);
        editor.setSelection(new monacoRef.current.Range(from.lineNumber, from.column, to.lineNumber, to.column));
      }
      if (!modelTextIs(model, doc.text)) {
        editor.executeEdits('external', [{ range: model.getFullModelRange(), text: doc.text, forceMoveMarkers: true }]);
        editor.pushUndoStop();
      }
      restoreSelection();
    } finally {
      applyingExternal.current = false;
    }
  }, [doc, ready]);

  // ---- 실행 오류 마킹: 실패한 문장의 줄 번호 옆에 막대 표시 (문장 시작부터 줄 끝까지 마우스를 올리면 오류 메시지).
  // 내용 교체(탭 전환) 뒤에 다시 그리고, 이후 편집에는 Monaco 장식이 함께 움직인다
  const errorDecorations = useRef<any>(null);
  useEffect(() => {
    if (!ready) return;
    const editor = editorRef.current;
    const monaco = monacoRef.current;
    const model = editor?.getModel();
    if (!model) return;
    errorDecorations.current ??= editor.createDecorationsCollection();
    const length = model.getValueLength();
    errorDecorations.current.set(
      (errorMarks ?? [])
        .filter((m) => m.offset >= 0 && m.offset <= length)
        .map((m) => {
          const pos = model.getPositionAt(m.offset);
          return {
            range: new monaco.Range(pos.lineNumber, pos.column, pos.lineNumber, model.getLineMaxColumn(pos.lineNumber)),
            options: {
              hoverMessage: { value: m.message },
              linesDecorationsClassName: 'sql-run-error-line',
              stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
            },
          };
        }),
    );
  }, [errorMarks, doc, ready]);

  // ---- 실행 표시: 실행 중인 문장 첫 줄 왼쪽에 회전 원, 완료되면 녹색 원 (다음 실행에서 지운다).
  // 오류 마킹과 같이 내용 교체(탭 전환) 뒤에 다시 그리고, 이후 편집에는 Monaco 장식이 함께 움직인다
  const runDecorations = useRef<any>(null);
  useEffect(() => {
    if (!ready) return;
    const editor = editorRef.current;
    const monaco = monacoRef.current;
    const model = editor?.getModel();
    if (!model) return;
    runDecorations.current ??= editor.createDecorationsCollection();
    const length = model.getValueLength();
    runDecorations.current.set(
      (runMarks ?? [])
        .filter((m) => m.offset >= 0 && m.offset <= length)
        .map((m) => {
          const pos = model.getPositionAt(m.offset);
          return {
            range: new monaco.Range(pos.lineNumber, 1, pos.lineNumber, 1),
            options: {
              linesDecorationsClassName: m.state === 'running' ? 'sql-run-mark-running' : 'sql-run-mark-done',
              linesDecorationsTooltip: m.state === 'running' ? t('editor.runMark.running') : t('editor.runMark.done'),
              stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
            },
          };
        }),
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runMarks, doc, ready]);

  // ---- 컬럼 선택 모드 동기화
  // 모드를 바꿀 때 지금 선택 영역도 새 모드 기준으로 바꾼다.
  //  블록(일반) → 컬럼: 여러 줄 선택을 시작/끝 열 사이의 사각형(줄마다 선택)으로
  //  컬럼 → 블록: 줄마다의 선택들을 첫 선택의 시작부터 마지막 선택의 끝까지 이어진 선택으로
  useEffect(() => {
    if (!ready || !editorRef.current || !monacoRef.current) return;
    const editor = editorRef.current;
    const monaco = monacoRef.current;
    if (editor.getOption(monaco.editor.EditorOption.columnSelection) === !!columnMode) return;
    editor.updateOptions({ columnSelection: !!columnMode });
    const model = editor.getModel();
    const sels: any[] = editor.getSelections() ?? [];
    if (!model || sels.length === 0) return;
    if (columnMode) {
      if (sels.length !== 1 || sels[0].startLineNumber === sels[0].endLineNumber) return;
      const s = sels[0];
      // 선택을 시작한 쪽(anchor)과 커서 쪽의 열로 사각형을 만든다
      const fromCol = s.selectionStartColumn;
      const toCol = s.positionColumn;
      const down = s.positionLineNumber >= s.selectionStartLineNumber;
      const lines: number[] = [];
      for (let l = s.startLineNumber; l <= s.endLineNumber; l++) lines.push(l);
      if (!down) lines.reverse();
      editor.setSelections(
        lines.map((l) => {
          const max = model.getLineMaxColumn(l);
          return new monaco.Selection(l, Math.min(fromCol, max), l, Math.min(toCol, max));
        }),
      );
    } else {
      if (sels.length < 2) return;
      const sorted = [...sels].sort((a, b) => a.startLineNumber - b.startLineNumber || a.startColumn - b.startColumn);
      const first = sorted[0];
      const last = sorted[sorted.length - 1];
      // 커서가 위쪽 줄에 있었으면(위로 끌어 선택) 방향을 유지한다
      const up = sels[sels.length - 1].positionLineNumber < sels[0].positionLineNumber;
      editor.setSelection(
        up
          ? new monaco.Selection(last.endLineNumber, last.endColumn, first.startLineNumber, first.startColumn)
          : new monaco.Selection(first.startLineNumber, first.startColumn, last.endLineNumber, last.endColumn),
      );
    }
  }, [columnMode, ready]);

  // ---- 키맵: 설정이 바뀔 때마다 액션 재등록
  useEffect(() => {
    if (!ready) return;
    const monaco = monacoRef.current;
    const editor = editorRef.current;
    const disposables: { dispose: () => void }[] = [];

    // 앱 단축키와 겹치는 Monaco 기본 단축키는 해제한다 (앱 동작만 실행되도록)
    releaseConflictingMonacoKeys(monaco, editor, settings.keymap);

    // 넓혀 온 선택 단계 (문서 오프셋). 맨 위가 지금 선택과 다르면(다른 곳을 선택함) 새로 시작한다
    const toRange = (s: any) => {
      const model = editor.getModel();
      return { start: model.getOffsetAt(s.getStartPosition()), end: model.getOffsetAt(s.getEndPosition()) };
    };
    const applyRange = (r: { start: number; end: number }) => {
      const model = editor.getModel();
      const a = model.getPositionAt(r.start);
      const b = model.getPositionAt(r.end);
      const sel = new monaco.Selection(a.lineNumber, a.column, b.lineNumber, b.column);
      editor.setSelection(sel);
      editor.revealRangeInCenterIfOutsideViewport(sel);
    };
    const sameRange = (x?: { start: number; end: number }, y?: { start: number; end: number }) => !!x && !!y && x.start === y.start && x.end === y.end;
    const growSelection = () => {
      const model = editor.getModel();
      const sel = editor.getSelection();
      if (!model || !sel) return;
      const cur = toRange(sel);
      const stack = expandStack.current;
      if (!sameRange(stack[stack.length - 1], cur)) expandStack.current = [cur];
      const kind = connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom';
      const next = expandSelection(modelText(model), cur, splitOptionsFor(kind));
      if (!next) return;
      expandStack.current.push(next);
      applyRange(next);
    };
    const shrinkSelection = () => {
      const sel = editor.getSelection();
      if (!sel) return;
      const stack = expandStack.current;
      if (stack.length < 2 || !sameRange(stack[stack.length - 1], toRange(sel))) return;
      stack.pop();
      applyRange(stack[stack.length - 1]);
    };

    const builtin: Partial<Record<ActionId, () => void>> = {
      duplicateLine: () => editor.trigger('keymap', 'editor.action.copyLinesDownAction', null),
      deleteLine: () => editor.trigger('keymap', 'editor.action.deleteLines', null),
      toggleColumnMode: () => onActionRef.current('toggleColumnMode'),
      // 커서 위치 오브젝트의 정의를 Quick View 창으로 (읽는 동안은 읽는 중 표시)
      quickDefinition: () => {
        const model = editor.getModel();
        const pos = editor.getPosition();
        const describe = quickDescribeRef.current;
        if (!model || !pos || !describe) return;
        const seq = ++quickSeq.current;
        const at = { lineNumber: pos.lineNumber, column: pos.column };
        setQuick({ id: seq, pos: at, loading: true, content: null });
        describe(model, pos)
          .catch((err): QuickViewContent => ({ message: String(err) }))
          .then((content) => {
            if (seq !== quickSeq.current) return;
            setQuick((q) => (q && q.id === seq ? { ...q, loading: false, content } : q));
            // 코멘트·인덱스가 캐시에 없으면 정의를 먼저 보여 주고 DB 에서 따로 읽는다
            const more = content.loadDetails;
            if (!more) return;
            more()
              .catch((err): Partial<QuickViewContent> => ({ detailsError: String(err) }))
              .then((extra) => {
                if (seq !== quickSeq.current) return;
                setQuick((q) => (q && q.id === seq && q.content ? { ...q, content: { ...q.content, ...extra, detailsLoading: false, loadDetails: undefined } } : q));
              });
          });
      },
      // 선택 영역 넓히기/좁히기 (SQL 구조 단위). 좁히기는 넓혀 온 단계를 되돌린다
      expandSelection: () => growSelection(),
      expandSelectionAlt: () => growSelection(),
      shrinkSelection: () => shrinkSelection(),
      shrinkSelectionAlt: () => shrinkSelection(),
      // 다음 오류(구문/스키마 검사의 빨간 구불선) 위치로 커서를 옮기고 설명을 띄운다. 마지막 오류 다음은 첫 오류로 돌아간다
      nextError: () => {
        const model = editor.getModel();
        const pos = editor.getPosition();
        if (!model || !pos) return;
        const markers = monaco.editor
          .getModelMarkers({ resource: model.uri, owner: 'sql-validator' })
          .filter((m: any) => m.severity === monaco.MarkerSeverity.Error)
          .sort((a: any, b: any) => a.startLineNumber - b.startLineNumber || a.startColumn - b.startColumn);
        if (markers.length === 0) return;
        const after = (m: any) => m.startLineNumber > pos.lineNumber || (m.startLineNumber === pos.lineNumber && m.startColumn > pos.column);
        const next = markers.find(after) ?? markers[0];
        editor.setSelection(new monaco.Selection(next.startLineNumber, next.startColumn, next.startLineNumber, next.startColumn));
        editor.revealPositionInCenterIfOutsideViewport({ lineNumber: next.startLineNumber, column: next.startColumn });
        editor.trigger('keymap', 'editor.action.showHover', { focus: false });
      },
      // 다음 같은 단어/선택 영역을 선택에 추가 (멀티 커서).
      // 이름 하나 전체를 골랐으면 선택 하이라이트와 같은 기준(별칭은 같은 별칭, 컬럼명 등은 같은 이름, 커서의 문장 안)으로 찾고,
      // 아무것도 고르지 않았거나 이름의 일부/여러 단어를 골랐으면 Monaco 기본 동작(문자 단위)
      selectNextOccurrence: () => {
        const model = editor.getModel();
        const sels = editor.getSelections() ?? [];
        const first = sels[0];
        const all = model && first && !first.isEmpty() ? sameNamesOf(model, model.getOffsetAt(first.getStartPosition()), model.getOffsetAt(first.getEndPosition())) : null;
        if (!all) {
          editor.trigger('keymap', 'editor.action.addSelectionToNextFindMatch', null);
          return;
        }
        const chosen = sels.map((s: any) => ({ start: model.getOffsetAt(s.getStartPosition()), end: model.getOffsetAt(s.getEndPosition()) }));
        const next = nextOccurrence(all, chosen);
        if (!next) return;
        const a = model.getPositionAt(next.start);
        const b = model.getPositionAt(next.end);
        const sel = new monaco.Selection(a.lineNumber, a.column, b.lineNumber, b.column);
        editor.setSelections([...sels, sel]);
        editor.revealRange(sel);
      },
      // 마지막으로 추가한 선택을 뺀다 (하나만 남으면 그대로)
      unselectOccurrence: () => {
        const sels = editor.getSelections() ?? [];
        if (sels.length < 2) return;
        const rest = sels.slice(0, -1);
        editor.setSelections(rest);
        editor.revealRange(rest[rest.length - 1]);
      },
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

    const provider = monaco.languages.registerCompletionItemProvider(SQL_LANGUAGE_IDS, {
      provideCompletionItems: (model: any, position: any) => {
        // 제공자는 언어 전체에 등록된다: 에디터를 나눴을 때 다른 창의 에디터 몫까지 겹쳐 내지 않도록 자기 모델만 답한다
        if (model !== editorRef.current?.getModel()) return { suggestions: [] };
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

  // ---- 접속한 DBMS 의 언어: 글자 색의 내장 함수가 DBMS 마다 다르다. 탭을 바꾸거나 접속을 바꾸면 그 탭의 모델에 맞춘다
  useEffect(() => {
    if (!ready) return;
    void loadBuiltins(dbKind);
    const model = editorRef.current?.getModel();
    const language = sqlLanguageFor(dbKind);
    if (model && model.getLanguageId() !== language) monacoRef.current.editor.setModelLanguage(model, language);
  }, [ready, dbKind, modelKey]);

  // ---- 인자 도움말: `(` 나 `,` 를 치면 내장 함수의 인자 모양과 지금 인자
  useEffect(() => {
    if (!ready) return;
    const help = registerSignatureHelp(monacoRef.current, helpRef.current, (model) => (model === editorRef.current?.getModel() ? modelText(model) : null));
    return () => help.dispose();
  }, [ready]);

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
      Procedure: K.Method,
      Sequence: K.Constant,
      Keyword: K.Keyword,
    };

    // 자동 완성 항목을 골랐을 때: 서버에 알려 그 접속의 가중치를 올린다 (다음 목록에서 위로). 에디터마다 따로 등록
    const acceptCommand = `dbms.completionAccepted.${++acceptCommandSeq}`;
    const accept = monaco.editor.registerCommand(acceptCommand, (_accessor: unknown, url: string | null, kind: string, label: string, retrigger: boolean) => {
      if (url) postJson('/api/autocomplete/accept', { connection_url: url, connection_id: connectionIdRef.current, kind, label }).catch(() => undefined);
      if (retrigger) editorRef.current?.trigger('accept', 'editor.action.triggerSuggest', null);
    });

    const provider = monaco.languages.registerCompletionItemProvider(SQL_LANGUAGE_IDS, {
      triggerCharacters: ['.', ' '],
      provideCompletionItems: async (model: any, position: any) => {
        if (model !== editorRef.current?.getModel()) return { suggestions: [] };
        const word = model.getWordUntilPosition(position);
        const range = {
          startLineNumber: position.lineNumber,
          endLineNumber: position.lineNumber,
          startColumn: word.startColumn,
          endColumn: word.endColumn,
        };

        // 커서가 있는 문장만 서버로 보낸다 (스크립트 전체를 보내지 않음)
        const full: string = modelText(model);
        const cursor: number = model.getOffsetAt(position);
        const kindNow = connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom';
        const stmt = statementAtOffset(full, cursor, splitOptionsFor(kindNow));
        const inside = stmt && cursor >= stmt.start && cursor <= stmt.end + 1;
        // 문장 텍스트는 끝 공백이 잘려 있다: 커서까지 친 공백을 붙여 보낸다
        // (`FROM ` 에서 공백이 빠지면 서버가 `FROM` 을 입력 중인 단어로 보고 FROM 을 다시 제안한다)
        const sql = inside ? full.slice(stmt!.start, Math.max(stmt!.end, cursor)) : full;
        const relative = inside ? cursor - stmt!.start : cursor;
        // 서버는 유니코드 문자 단위 오프셋을 쓴다 (UTF-16 코드 유닛 → 문자 수)
        const offset = Array.from(sql.slice(0, relative)).length;

        const url = connectionUrlRef.current;
        try {
          const res = await postJson('/api/autocomplete', {
            kind: url ? dbKindFromUrl(url) : 'custom',
            connection_url: url ?? null,
            connection_id: connectionIdRef.current,
            sql,
            offset,
            limit: COMPLETION_LIMIT,
          });
          if (!res.ok) return { suggestions: [] };
          const items: { label: string; kind: string; detail?: string; insert_text?: string; sort: string; note?: string; keys?: KeyInfo; builtin?: boolean; deprecated?: boolean }[] = await res.json();
          // 컬럼의 PK·인덱스: 목록에서 설명 글자(note)를 아이콘으로 바꿔 그릴 때 쓴다
          for (const item of items) if (item.note && item.keys) registerKeyInfo(item.note, item.keys);

          const lineBefore: string = model.getLineContent(position.lineNumber).slice(0, word.startColumn - 1);
          return {
            // 글자를 칠 때마다 서버에 다시 묻는다. Monaco 는 완전한 목록이면 이어서 친 글자로 받아 둔 목록만 거르므로
            // (1) 상한에서 잘린 목록이면 `FROM ` 에서 받은 앞쪽 300개 중 `t` 와 비슷한 것만 남고
            // (2) 서버가 문맥으로 거른 결과(끝까지 친 `from` 과 똑같은 FROM, 이미 있는 절 키워드는 빼기)가 반영되지 않는다
            incomplete: true,
            suggestions: items.map((item) => {
              // 함수/프로시저는 파라미터 자리(`${1:P_ID}`)가 있는 스니펫
              const isFunction = item.kind === 'Function' || item.kind === 'Procedure';
              const isSchema = item.kind === 'Schema';
              // `@@ROWCOUNT`: 이미 친 `@` 까지 바꾼다 (`@` 는 단어에 들어가지 않는다)
              const typedAt = item.label.startsWith('@@') ? (lineBefore.match(/@{1,2}$/)?.[0].length ?? 0) : 0;
              return {
                // 컬럼의 PK·인덱스(이름#순서)는 목록의 모든 줄에 보이도록 오른쪽 설명으로
                // 내장 함수는 이름 옆에 인자 모양
                label: item.note || item.builtin ? { label: item.label, detail: item.builtin ? formBeside(item.label, item.detail) : undefined, description: item.note } : item.label,
                kind: kindMap[item.kind] ?? K.Text,
                detail: item.detail ?? undefined,
                insertText: item.insert_text ?? item.label,
                insertTextRules: isFunction ? monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet : undefined,
                sortText: item.sort,
                // 밑줄을 뺀 이름도 붙여 둔다: Monaco 가 받아 둔 목록을 거를 때도 `TBABC` 로 `TB_ABC_DEF` 를 찾게
                filterText: item.label.startsWith('@@') ? item.label.slice(2 - typedAt) : item.label.includes('_') ? `${item.label} ${item.label.replace(/_/g, '')}` : item.label,
                range: typedAt ? { ...range, startColumn: range.startColumn - typedAt } : range,
                tags: item.deprecated ? [monaco.languages.CompletionItemTag.Deprecated] : undefined,
                // 설명을 찾을 때 쓴다 (resolveCompletionItem)
                builtinName: item.builtin ? item.label : undefined,
                builtinKind: kindNow,
                // 고른 항목을 서버에 알려 가중치를 올린다 (`HR.` / `e.` 는 넣은 뒤 이어서 후보를 다시 연다)
                command: { id: acceptCommand, title: '', arguments: [url ?? null, item.kind, item.label, isSchema] },
              };
            }),
          };
        } catch {
          return { suggestions: [] };
        }
      },
      resolveCompletionItem: (item: any) => resolveBuiltin(helpRef.current, item),
    });
    return () => {
      provider.dispose();
      accept.dispose();
    };
  }, [ready]);

  // ---- 별칭/인라인 뷰: Ctrl+클릭(정의로 이동), 마우스 hover(테이블 이름 또는 인라인 뷰 정의).
  // ---- 테이블 이름(별칭 아님): Ctrl+클릭으로 테이블 정의 탭을 연다 (Ctrl 을 누르고 올리면 밑줄).
  // ---- 프로시저/함수 호출 이름: Ctrl+클릭으로 정의를 새 탭에 연다.
  // ---- Ctrl+Q(quickDefinition): 커서 위치 오브젝트의 정의를 hover 로 보여 준다
  useEffect(() => {
    if (!ready) return;
    const monaco = monacoRef.current;

    const editorKind = () => (connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom');
    // 커서가 있는 문장과 그 안의 상대 위치 (스크립트 전체가 아니라 문장 하나만 본다).
    // text 는 이름을 찾을 때 쓰고(Oracle 의 q 따옴표는 보통 문자열로 바꾼 것), 화면에는 원문 raw 를 보여 준다
    const statementAt = (model: any, position: any) => {
      const full: string = modelText(model);
      const offset: number = model.getOffsetAt(position);
      const kind = connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom';
      const stmt = statementAtOffset(full, offset, splitOptionsFor(kind));
      const inside = stmt && offset >= stmt.start && offset <= stmt.end;
      const base = inside ? stmt!.start : 0;
      const raw = inside ? stmt!.text : full;
      return { text: kind === 'oracle' ? plainQQuotes(raw) : raw, raw, base, rel: offset - base };
    };
    const rangeOf = (model: any, base: number, start: number, end: number) => {
      const s = model.getPositionAt(base + start);
      const e = model.getPositionAt(base + end);
      return new monaco.Range(s.lineNumber, s.column, e.lineNumber, e.column);
    };
    // 커서/마우스 위치의 이름이 별칭으로 쓰였으면(`e.` 또는 별칭 선언) 그 정의
    const aliasAt = (text: string, rel: number) => {
      const n = nameAt(text, rel);
      if (!n) return null;
      const defs = findAliases(text);
      if (!n.followedByDot && !defs.some((d) => d.aliasStart === n.start)) return null;
      const def = resolveAlias(text, n.name, rel, defs);
      // 테이블 이름 자체 위(별칭 없는 `FROM emp`)는 이동할 곳이 없다
      if (!def || (n.start >= def.target.start && n.end <= def.target.end)) return null;
      return { n, def };
    };
    const dedent = (s: string) => {
      const lines = s.split('\n');
      const pad = Math.min(...lines.slice(1).filter((l) => l.trim()).map((l) => l.match(/^\s*/)![0].length), Infinity);
      return pad === Infinity ? s : [lines[0], ...lines.slice(1).map((l) => l.slice(pad))].join('\n');
    };
    const code = (s: string) => '```' + sqlLanguageFor(editorKind()) + '\n' + s.replace(/```/g, "'''") + '\n```';
    const aliasMarkdown = (def: AliasDef, raw: string) =>
      def.target.kind === 'table'
        ? tRef.current('editor.aliasTable', { alias: def.alias, table: def.target.text })
        : `${tRef.current(def.cte ? 'editor.aliasCte' : 'editor.aliasInlineView', { alias: def.alias })}\n\n${code(dedent(raw.slice(def.target.start, def.target.end)))}`;

    const definition = monaco.languages.registerDefinitionProvider(SQL_LANGUAGE_IDS, {
      provideDefinition: (model: any, position: any) => {
        if (model !== editorRef.current?.getModel()) return null;
        const { text, base, rel } = statementAt(model, position);
        const hit = aliasAt(text, rel);
        if (hit) return { uri: model.uri, range: rangeOf(model, base, hit.def.target.start, hit.def.target.end) };
        // 테이블 이름 위: 제자리를 정의로 돌려 Ctrl 밑줄만 보이게 한다 (탭 열기는 아래 마우스 처리)
        const table = onOpenTableRef.current ? tableRefAt(text, rel) : null;
        if (table) return { uri: model.uri, range: rangeOf(model, base, table.start, table.end) };
        const routine = onOpenRoutineRef.current ? routineRefAt(text, rel, routineExcludeFor(editorKind())) : null;
        if (routine && !isDatepartAt(text, routine.start, splitOptionsFor(editorKind()))) return { uri: model.uri, range: rangeOf(model, base, routine.start, routine.end) };
        return null;
      },
    });

    // Ctrl(macOS ⌘)+클릭한 자리가 테이블 이름이면 테이블 정의 탭, 프로시저/함수 호출이면 그 정의 탭
    const mac = isMac();
    const mouse = editorRef.current.onMouseUp((e: any) => {
      const ev = e.event;
      if (!(mac ? ev.metaKey : ev.ctrlKey) || ev.altKey || ev.shiftKey || !e.target?.position) return;
      if (e.target.type !== monaco.editor.MouseTargetType.CONTENT_TEXT) return;
      const model = editorRef.current?.getModel();
      if (!model) return;
      const { text, rel } = statementAt(model, e.target.position);
      const ref = (parts: string[]) => ({ schema: parts.length > 1 ? parts[parts.length - 2] : null, name: parts[parts.length - 1] });
      const open = onOpenTableRef.current;
      const table = open ? tableRefAt(text, rel) : null;
      if (open && table) {
        open(ref(table.parts));
        return;
      }
      const openRoutine = onOpenRoutineRef.current;
      const routine = openRoutine ? routineRefAt(text, rel, routineExcludeFor(editorKind())) : null;
      if (openRoutine && routine && !isDatepartAt(text, routine.start, splitOptionsFor(editorKind()))) openRoutine(ref(routine.parts));
    });

    // 마우스 hover: 별칭이면 그 정의, 아니면 내장 함수의 설명 (Ctrl+Q 정의 보기는 Quick View 창)
    const hover = monaco.languages.registerHoverProvider(SQL_LANGUAGE_IDS, {
      provideHover: async (model: any, position: any) => {
        if (model !== editorRef.current?.getModel()) return null;
        const { text, raw, base, rel } = statementAt(model, position);
        const hit = aliasAt(text, rel);
        if (!hit) {
          const fn = await builtinHover(helpRef.current, text, rel);
          return fn && !model.isDisposed() ? { range: rangeOf(model, base, fn.start, fn.end), contents: fn.contents } : null;
        }
        return { range: rangeOf(model, base, hit.n.start, hit.n.end), contents: [{ value: aliasMarkdown(hit.def, raw) }] };
      },
    });

    // Ctrl+Q: 커서 위치 오브젝트의 정의 (테이블/뷰는 코멘트·인덱스도)
    quickDescribeRef.current = async (model: any, position: any): Promise<QuickViewContent> => {
      const { text, raw, rel } = statementAt(model, position);
      const n = nameAt(text, rel);
      if (!n || isDatepartAt(text, n.start, splitOptionsFor(editorKind()))) return { message: tRef.current('editor.defNoObject') };
      const defs = findAliases(text);
      // `e.name` 의 컬럼 위면 e 가 가리키는 테이블, 별칭 위면 그 정의
      const viaQualifier = n.qualifier ? resolveAlias(text, n.qualifier, rel, defs) : null;
      const own = aliasAt(text, rel)?.def ?? null;
      const def = own ?? (viaQualifier && !defs.some((d) => d.target.kind === 'table' && d.target.parts?.join('.') === `${n.qualifier}.${n.name}`) ? viaQualifier : null);
      if (def && def.target.kind === 'subquery') {
        return { lead: tRef.current(def.cte ? 'editor.aliasCte' : 'editor.aliasInlineView', { alias: def.alias }), code: dedent(raw.slice(def.target.start, def.target.end)), language: sqlLanguageFor(editorKind()) };
      }
      const parts = def ? def.target.parts! : n.qualifier ? [n.qualifier, n.name] : [n.name];
      const url = connectionUrlRef.current;
      if (!url) return { message: tRef.current('editor.defNoConnection') };
      const res = await postJson('/api/schema/describe', {
        kind: dbKindFromUrl(url),
        connection_url: url,
        connection_id: connectionIdRef.current,
        schema: parts.length > 1 ? parts[parts.length - 2] : null,
        name: parts[parts.length - 1],
        defer_details: true,
      });
      type Details = {
        comment?: string;
        column_comments?: { column: string; comment: string }[];
        indexes?: { name: string; unique: boolean; columns: string[] }[];
        details_cached_at?: number;
        details_error?: string;
      };
      const detailsOf = (d: Details): Partial<QuickViewContent> => ({
        comment: d.comment ?? null,
        columnComments: d.column_comments ?? null,
        indexes: d.indexes ?? null,
        cachedAt: d.details_cached_at ?? null,
        detailsError: d.details_error ?? null,
      });
      const d: Details & {
        kind?: string;
        schema?: string;
        name?: string;
        via_synonym?: string;
        text?: string;
        error?: string;
        details_pending?: { schema: string; name: string };
      } = res.ok ? await res.json() : {};
      if (!d.kind || !d.text) {
        return { message: tRef.current('editor.defNotFound', { name: parts.join('.') }) + (d.error ? `\n\n${localizeServerNote(d.error, tRef.current)}` : '') };
      }
      const pending = d.details_pending;
      return {
        lead: def ? tRef.current('editor.aliasTable', { alias: def.alias, table: def.target.text }) : undefined,
        title: { kind: d.kind, name: `${d.schema ? `${d.schema}.` : ''}${d.name}`, synonym: d.via_synonym },
        code: d.text,
        language: sqlLanguageFor(editorKind()),
        ...detailsOf(d),
        detailsLoading: !!pending,
        loadDetails: pending
          ? async () => {
              const r = await postJson('/api/schema/table-details', { kind: dbKindFromUrl(url), connection_url: url, schema: pending.schema, name: pending.name });
              if (!r.ok) throw new Error(`HTTP ${r.status}`);
              return detailsOf(await r.json());
            }
          : undefined,
      };
    };
    return () => {
      definition.dispose();
      hover.dispose();
      mouse.dispose();
      quickDescribeRef.current = null;
    };
  }, [ready]);

  // ---- Quick View 창: 화면에 떠 있는 창. 옮기기 전에는 에디터 스크롤을 따라간다
  const quickOpen = quick !== null;
  useEffect(() => {
    if (!ready || !quickOpen) return;
    const editor = editorRef.current;
    const scroll = editor.onDidScrollChange(() => setQuickScroll((n) => n + 1));
    const layout = editor.onDidLayoutChange(() => setQuickScroll((n) => n + 1));
    const bump = () => setQuickScroll((n) => n + 1);
    window.addEventListener('resize', bump);
    return () => {
      scroll.dispose();
      layout.dispose();
      window.removeEventListener('resize', bump);
    };
  }, [ready, quickOpen]);

  useEffect(() => {
    if (!ready) return;
    // 다른 탭의 내용으로 바뀌면 닫는다
    const modelChange = editorRef.current.onDidChangeModel(() => setQuick(null));
    return () => modelChange.dispose();
  }, [ready]);

  // 커서 줄의 화면 좌표 (줄이 화면 밖이면 에디터 가장자리로)
  const quickAnchor = useMemo<QuickAnchor | null>(() => {
    const editor = editorRef.current;
    if (!quick || !editor) return null;
    const dom: HTMLElement | null = editor.getDomNode();
    const v = editor.getScrolledVisiblePosition(quick.pos);
    if (!dom || !v) return null;
    const r = dom.getBoundingClientRect();
    const top = Math.max(r.top, Math.min(r.top + v.top, r.bottom - v.height));
    return { left: r.left + v.left, top, bottom: top + v.height };
    // quickScroll: 스크롤·레이아웃이 바뀌면 다시 잰다
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [quick?.id, quick?.pos, quickScroll]);

  // 닫기: 창 밖을 누르거나(다른 컴포넌트·에디터 포함) Esc. 입력·커서 이동·스크롤로는 닫히지 않는다
  useEffect(() => {
    if (!quickOpen) return;
    const close = () => {
      quickSeq.current++;
      setQuick(null);
    };
    const onPointer = (e: PointerEvent) => {
      if (quickNode && e.target instanceof Node && quickNode.contains(e.target)) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      // 다른 Esc 동작(자동 완성 닫기 등)보다 먼저 이 창만 닫는다
      e.preventDefault();
      e.stopPropagation();
      close();
    };
    window.addEventListener('pointerdown', onPointer, true);
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('pointerdown', onPointer, true);
      window.removeEventListener('keydown', onKey, true);
    };
  }, [quickOpen, quickNode]);

  // vs-dark 기반. 문자열은 주석(#6A9955)보다 밝은 녹색으로 구분한다.
  // 나머지 구문 색은 저채도 다크 IDE 톤(DESIGN.md)에 맞추고, 배경 #1e1f22 대비 4.5:1 이상을 유지한다.
  // 테이블·스키마 이름은 sqlLanguage 의 `table` 토큰(회색), 나머지 identifier(컬럼명 등)는 분홍색.
  const handleBeforeMount: BeforeMount = (monaco) => {
    registerSqlLanguage(monaco);
    monaco.editor.defineTheme('db-dark', {
      base: 'vs-dark',
      inherit: true,
      // DataGrip 기본 Dark 컬러 스킴 값. 대비는 배경 #1e1f22 기준.
      rules: [
        { token: '', foreground: 'BCBEC4' }, // 기본 텍스트 8.87:1
        { token: 'string', foreground: '6AAB73' }, // 녹색 6.03:1
        { token: 'string.sql', foreground: '6AAB73' },
        { token: 'comment', foreground: '7A7E85' }, // 회색 4.04:1 (DataGrip 원값, 4.5:1 미만)
        { token: 'comment.sql', foreground: '7A7E85' },
        { token: 'comment.quote.sql', foreground: '7A7E85' },
        { token: 'keyword', foreground: 'CF8E6D' }, // 주황 6.08:1
        { token: 'keyword.sql', foreground: 'CF8E6D' },
        { token: 'number', foreground: '2AACB8' }, // 청록 6.04:1
        { token: 'number.sql', foreground: '2AACB8' },
        { token: 'identifier', foreground: 'C77DBB' }, // 분홍 5.56:1 (컬럼명 등)
        { token: 'identifier.sql', foreground: 'C77DBB' },
        { token: 'predefined', foreground: '56A8F5' }, // 하늘 6.53:1 (내장 함수)
        { token: 'predefined.sql', foreground: '56A8F5' },
        { token: 'table', foreground: 'BCBEC4' }, // 스키마·테이블명 = 기본 텍스트
        { token: 'table.sql', foreground: 'BCBEC4' },
        { token: 'operator', foreground: 'BCBEC4' },
        { token: 'operator.sql', foreground: 'BCBEC4' },
        { token: 'delimiter', foreground: 'BCBEC4' },
        { token: 'delimiter.sql', foreground: 'BCBEC4' },
        { token: 'variable', foreground: 'D5B778' }, // 금색 7.6:1 (바인딩 변수 :name / $name)
        { token: 'variable.sql', foreground: 'D5B778' },
      ],
      colors: {
        'editor.background': '#1E1F22',
        'editor.foreground': '#BCBEC4',
        'editorLineNumber.foreground': '#4B5059',
        'editorLineNumber.activeForeground': '#A1A3AB',
        'editor.lineHighlightBackground': '#26282E',
        'editor.selectionBackground': '#214283',
        // NOLOCK 경고 구불선: 경고 색 토큰 (DESIGN.md color.warning)
        'editorWarning.foreground': '#f78a2e',
        // 쿼리 비교 창(QueryCompare): 기본 차이 색은 끄고 코드/주석 차이를 직접 칠한다
        'diffEditor.insertedTextBackground': '#00000000',
        'diffEditor.removedTextBackground': '#00000000',
        'diffEditor.insertedLineBackground': '#00000000',
        'diffEditor.removedLineBackground': '#00000000',
        'diffEditorGutter.insertedLineBackground': '#00000000',
        'diffEditorGutter.removedLineBackground': '#00000000',
        'diffEditorOverview.insertedForeground': '#00000000',
        'diffEditorOverview.removedForeground': '#00000000',
      },
    });
  };

  /** 선택 범위가 이름 하나 전체이면 같은 기준의 이름 위치 (커서의 문장 안), 아니면 null (문자 단위로 처리) */
  const sameNamesOf = (model: any, start: number, end: number) => {
    const kind = connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom';
    return nameOccurrences(modelText(model), start, end, splitOptionsFor(kind));
  };

  const handleEditorDidMount: OnMount = (editor, monaco) => {
    editorRef.current = editor;
    monacoRef.current = monaco;

    // ---- 같은 이름/선택 영역 하이라이트. Monaco 의 하이라이트(선택 문자열, 커서의 단어)는 끄고 여기서 그린다.
    //  - 커서가 이름 안에 있거나 이름 하나 전체를 골랐으면 같은 기준(별칭은 같은 별칭만, 컬럼명 등은 같은 이름만, 커서의 문장 안)
    //  - 그 밖의 선택(이름의 일부, 여러 단어)은 같은 문자열 (대소문자 무시, 한 줄 선택만)
    const highlights = editor.createDecorationsCollection();
    const toRange = (model: any, start: number, end: number) => {
      const a = model.getPositionAt(start);
      const b = model.getPositionAt(end);
      return new monaco.Range(a.lineNumber, a.column, b.lineNumber, b.column);
    };
    const updateHighlights = () => {
      const model = editor.getModel();
      const sels = editor.getSelections() ?? [];
      const first = sels[0];
      if (!model || !first || first.startLineNumber !== first.endLineNumber) {
        highlights.clear();
        return;
      }
      let range: { start: number; end: number } | null = null;
      if (first.isEmpty()) {
        const at = nameAt(modelText(model), model.getOffsetAt(first.getPosition()));
        if (at) range = { start: at.start, end: at.end };
      } else {
        range = { start: model.getOffsetAt(first.getStartPosition()), end: model.getOffsetAt(first.getEndPosition()) };
      }
      const names = range ? sameNamesOf(model, range.start, range.end) : null;
      if (names) {
        highlights.set(names.map((o) => ({ range: toRange(model, o.start, o.end), options: { className: 'wordHighlightText' } })));
        return;
      }
      const text = first.isEmpty() ? '' : model.getValueInRange(first);
      if (!text.trim() || text.length > 200) {
        highlights.clear();
        return;
      }
      highlights.set(
        model
          .findMatches(text, false, false, false, null, false, 1000)
          .filter((m: any) => !sels.some((s: any) => s.equalsRange(m.range)))
          .map((m: any) => ({ range: m.range, options: { className: 'selectionHighlight' } })),
      );
    };
    let highlightTimer: ReturnType<typeof setTimeout> | null = null;
    editor.onDidChangeCursorSelection(() => {
      if (highlightTimer) clearTimeout(highlightTimer);
      highlightTimer = setTimeout(updateHighlights, 120);
    });
    // 입력 중에는 지운다 (다음 커서 이동에서 다시 그림)
    editor.onDidChangeModelContent(() => highlights.clear());

    // 내용 변경 알림. 라이브러리의 onChange 는 키 입력마다 전체 텍스트를 만들므로 쓰지 않는다
    editor.onDidChangeModelContent(() => {
      const model = editor.getModel();
      if (!model) return;
      dropModelText(model);
      if (!applyingExternal.current) onChangeRef.current({ length: model.getValueLength(), read: () => modelText(model) });
    });

    // 큰 문서 판정: 붙여넣기 등으로 기준을 넘거나 다시 작아지면 바꾼다 (변경 이벤트 처리가 끝난 뒤)
    let largeTimer: ReturnType<typeof setTimeout> | null = null;
    const checkLarge = () => {
      if (largeTimer) clearTimeout(largeTimer);
      largeTimer = setTimeout(() => {
        if (updateLargeMode(monaco, editor.getModel())) {
          setLargeHint(true);
          setTimeout(() => setLargeHint(false), 5000);
        }
      }, 0);
    };
    editor.onDidChangeModelContent(checkLarge);
    editor.onDidChangeModel(checkLarge);

    editor.onDidChangeModelContent(() => scheduleValidateRef.current());
    // 탭 전환으로 모델이 바뀌면 그 탭 내용을 다시 검사한다 (접속이 다를 수 있다)
    editor.onDidChangeModel(() => scheduleValidateRef.current());

    editor.onDidChangeCursorSelection((e) => {
      const model = editor.getModel();
      if (!model) return;
      onSelectionRef.current({
        offset: model.getOffsetAt(e.selection.getPosition()),
        selectedText: e.selection.isEmpty() ? '' : model.getValueInRange(e.selection),
        start: model.getOffsetAt(e.selection.getStartPosition()),
        end: model.getOffsetAt(e.selection.getEndPosition()),
      });
    });

    // 커서 위치 오브젝트 (사이드바 트리 동기화): 커서가 멈추면(또는 에디터에 포커스가 오면) 커서가 있는 문장만 분석
    let objectTimer: ReturnType<typeof setTimeout> | null = null;
    const reportObject = () => {
      if (objectTimer) clearTimeout(objectTimer);
      if (!onCursorObjectRef.current) return;
      objectTimer = setTimeout(() => {
        const report = onCursorObjectRef.current;
        const model = editor.getModel();
        const pos = editor.getPosition();
        if (!report || !model || !pos) return;
        const full: string = modelText(model);
        const offset: number = model.getOffsetAt(pos);
        const kind = connectionUrlRef.current ? dbKindFromUrl(connectionUrlRef.current) : 'custom';
        const stmt = statementAtOffset(full, offset, splitOptionsFor(kind));
        if (!stmt || offset < stmt.start || offset > stmt.end) return report(null);
        report(cursorObjectAt(stmt.text, offset - stmt.start, routineExcludeFor(kind), splitOptionsFor(kind)));
      }, 200);
    };
    editor.onDidChangeCursorPosition(reportObject);
    editor.onDidFocusEditorText(reportObject);

    // Ctrl+Shift+I 직접 등록 (브라우저 DevTools 방지 및 컬럼 모드 토글)
    editor.addCommand(
      monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.KeyI,
      () => onActionRef.current('toggleColumnMode'),
    );

    limitSuggestWidth(editor, SUGGEST_MAX_WIDTH_RATIO);
    openDetailsForBuiltins(editor);
    stackPopups(editor);
    // 자동 완성 목록의 PK·인덱스 표시를 아이콘으로 (마우스를 올리면 상세)
    const removeKeyIcons = installSuggestKeyIcons(editor, () => ({
      pk: tRef.current('complete.keyPk'),
      pkTitle: tRef.current('complete.keyPkTitle'),
      indexes: (n: number) => tRef.current('complete.keyIndexes', { n }),
      unique: 'UNIQUE',
      position: (n: number) => tRef.current('complete.keyPosition', { n }),
    }));
    editor.onDidDispose(removeKeyIcons);

    setReady(true);
  };

  // ---- Ctrl+마우스 휠: 에디터에 포커스가 있을 때 글꼴 크기를 1px 씩 키우고 줄인다 (설정에 저장, 모든 에디터에 적용).
  // 캡처 단계에서 받아 Monaco 스크롤과 브라우저 확대/축소가 함께 일어나지 않게 한다.
  // 터치패드는 작은 휠 값이 여러 번 오므로 한 칸(100) 만큼 모였을 때 한 단계씩 바꾼다
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let acc = 0;
    let hintTimer: ReturnType<typeof setTimeout> | null = null;
    const onWheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey) || settingsRef.current.wheelZoom === false) return;
      if (!editorRef.current?.hasTextFocus()) return;
      e.preventDefault();
      e.stopPropagation();
      acc += e.deltaMode === 0 ? e.deltaY : e.deltaY * 100;
      if (Math.abs(acc) < 100 && Math.abs(e.deltaY) < 50) return;
      const step = acc < 0 ? 1 : -1;
      acc = 0;
      const cur = settingsRef.current;
      const size = Math.min(EDITOR_FONT_MAX, Math.max(EDITOR_FONT_MIN, (cur.fontSize || EDITOR_FONT_SIZE) + step));
      if (size !== cur.fontSize) setEditor({ ...cur, fontSize: size });
      setZoomHint(size);
      if (hintTimer) clearTimeout(hintTimer);
      hintTimer = setTimeout(() => setZoomHint(null), 900);
    };
    host.addEventListener('wheel', onWheel, { capture: true, passive: false });
    return () => {
      host.removeEventListener('wheel', onWheel, { capture: true });
      if (hintTimer) clearTimeout(hintTimer);
    };
  }, [setEditor]);

  return (
    <div
      ref={hostRef}
      className="sql-editor-host relative flex-1 h-full w-full border-t border-jb-border overflow-hidden"
      style={{
        // 접속 환경 색의 안쪽 빛 (접속이 없으면 없음). 색은 상위가 환경 토큰에서 넘긴다
        boxShadow: primaryColor ? `inset 0 2px 8px -2px ${primaryColor}40` : undefined,
      }}
    >
      <Editor
        height="100%"
        // 새 모델의 언어. 접속이 바뀌면 위 효과가 모델의 언어를 바꾼다
        defaultLanguage={sqlLanguageFor(dbKind)}
        theme="db-dark"
        beforeMount={handleBeforeMount}
        defaultValue={doc.text}
        // 탭마다 모델을 따로 둔다. 창(분할)을 닫아도 모델은 남기고, 탭을 닫을 때 버린다 (disposeClosedTabModels)
        path={modelKey ? tabModelPath(modelKey) : undefined}
        keepCurrentModel={!!modelKey}
        onMount={handleEditorDidMount}
        options={{
          minimap: { enabled: false },
          // 선택 영역/커서 단어 하이라이트는 직접 그린다 (이름 단위 기준, handleEditorDidMount)
          selectionHighlight: false,
          occurrencesHighlight: 'off',
          // 글꼴: 설정 > 에디터 (Ctrl+휠로 크기 조절)
          fontSize,
          fontFamily: settings.editor.fontFamily?.trim() || EDITOR_FONT_FAMILY,
          lineHeight: settings.editor.lineHeight && settings.editor.lineHeight > 0 ? settings.editor.lineHeight : 0,
          fontWeight: settings.editor.fontWeight || 'normal',
          fontLigatures: !!settings.editor.fontLigatures,
          lineNumbers: 'on',
          scrollBeyondLastLine: false,
          automaticLayout: true,
          tabSize: 2,
          wordWrap: 'on',
          padding: { top: 8 },
          tabCompletion: 'onlySnippets',
          snippetSuggestions: 'top',
          // 자동 완성 팝업을 긴 컬럼명/타입까지 보이도록 넓힌다 (상한은 limitSuggestWidth: 에디터 폭의 50%)
          // (monaco-editor 0.57 에 있는 옵션이지만 타입 선언에는 아직 없다)
          suggest: { fitWidthToDetails: true } as Record<string, unknown>,
          quickSuggestions: true,
          // 경고/오류 hover 는 문장 아래에 띄운다. Monaco 기본값(above)은 위쪽 줄에서 hover 가
          // 에디터 위 툴바를 덮어 문장과 떨어져 보인다. 아래 공간이 모자랄 때만 위로 뜬다
          hover: { above: false },
          // 자동 완성 팝업이 결과 그리드 영역으로 넘어가도 가려지지 않게 body 쪽 노드에 그린다
          fixedOverflowWidgets: true,
          overflowWidgetsDomNode: getOverflowWidgetsNode(),
        }}
      />
      {zoomHint !== null && (
        <div
          role="status"
          className="pointer-events-none absolute top-2 right-6 z-10 px-2 py-1 rounded bg-jb-panel border border-jb-border text-[11px] text-jb-text font-mono"
        >
          {t('editor.fontSizeHint', { size: zoomHint })}
        </div>
      )}
      {largeHint && (
        <div
          role="status"
          className="pointer-events-none absolute top-2 right-6 z-10 px-2 py-1 rounded bg-jb-panel border border-jb-border text-[11px] text-jb-text"
        >
          {t('editor.largeMode')}
        </div>
      )}
      {quick &&
        createPortal(
          <QuickViewWindow key={quick.id} monaco={monacoRef.current} loading={quick.loading} content={quick.content} anchor={quickAnchor} nodeRef={setQuickNode} />,
          document.body,
        )}
    </div>
  );
};
