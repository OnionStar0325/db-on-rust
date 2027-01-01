import { useCallback, useEffect, useRef, useState } from 'react';
import type { Dispatch, RefObject, SetStateAction } from 'react';
import type { EditorChange, EditorDoc } from '../components/Editor';
import type { useMessage } from '../components/MessageDialog';
import type { TFunction } from '../i18n';
import type { ActionId, Settings } from '../settings';
import { ACTION_IDS, comboFromEvent } from '../settings/keymap';
import { multiSessionId } from '../tabs/tabs';
import { LARGE_SQL } from '../tabs/tabFiles';
import type { TabState, loadInitialTabs } from '../tabs/tabs';
import type { ConnectionProfile } from '../types';
import { postJson } from '../utils/api';
import { canCancelFrom } from '../utils/browserKeys';
import { lazyTextRef } from '../utils/modelText';
import { dbKindFromUrl } from '../utils/dbKind';
import { closeConfirmOpen } from './closeGuard';
import { LARGE_SQL_COMMIT_DELAY, SQL_COMMIT_DELAY, currentSchemaQuery, tabLabelOf } from './helpers';

/**
 * 에디터 SQL 상태.
 * sqlRef: 에디터의 최신 내용. 키 입력마다 갱신되지만 리렌더를 일으키지 않는다. 실행/포맷 등 핸들러는 항상 이것을 읽는다.
 * sql: 렌더용 스냅샷 (탭 미리보기, 탭 저장, 멀티 DB 모달). 입력이 멈춘 뒤(SQL_COMMIT_DELAY) 갱신된다.
 * editorDoc: 바깥에서 에디터 내용을 교체할 때(탭 전환, 포맷, 빠른 조회) 사용. rev 가 바뀔 때만 에디터에 반영된다.
 */
export function useEditorSql(initialSql: string, initialSelection?: EditorDoc['selection']) {
  const [sqlRef] = useState(() => lazyTextRef(initialSql));
  const [sql, setSql] = useState<string>(initialSql);
  const [editorDoc, setEditorDoc] = useState<EditorDoc>({ text: initialSql, rev: 0, selection: initialSelection });
  const sqlTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const cancelSqlCommit = () => {
    if (sqlTimer.current) clearTimeout(sqlTimer.current);
    sqlTimer.current = null;
  };

  // 에디터 입력: ref 는 즉시, 렌더용 상태는 디바운스
  const handleSqlChange = useCallback((change: EditorChange) => {
    sqlRef.defer(change.read);
    if (sqlTimer.current) clearTimeout(sqlTimer.current);
    sqlTimer.current = setTimeout(() => {
      sqlTimer.current = null;
      setSql(sqlRef.current);
    }, change.length > LARGE_SQL ? LARGE_SQL_COMMIT_DELAY : SQL_COMMIT_DELAY);
  }, [sqlRef]);

  // 에디터 내용을 바깥에서 교체. selection 을 주면 교체한 뒤 그 커서/선택으로 되돌린다 (탭 전환)
  const replaceSql = (text: string, selection?: EditorDoc['selection']) => {
    cancelSqlCommit();
    sqlRef.current = text;
    setSql(text);
    setEditorDoc((d) => ({ text, rev: d.rev + 1, selection }));
  };

  // 에디터 내용의 [start, end) 범위만 바깥에서 교체 (선택 영역 포맷팅)
  const replaceSqlRange = (start: number, end: number, text: string) => {
    cancelSqlCommit();
    const full = sqlRef.current.slice(0, start) + text + sqlRef.current.slice(end);
    sqlRef.current = full;
    setSql(full);
    setEditorDoc((d) => ({ text: full, rev: d.rev + 1, edit: { start, end, text } }));
  };

  useEffect(() => cancelSqlCommit, []);

  return { sqlRef, sql, editorDoc, handleSqlChange, replaceSql, replaceSqlRange };
}

/** 초기 접속 프로필 로드 (처음 한 번) */
export function useInitialConnections(
  initialTabs: ReturnType<typeof loadInitialTabs>,
  setConnections: Dispatch<SetStateAction<ConnectionProfile[]>>,
  setCurrentConnection: Dispatch<SetStateAction<ConnectionProfile | null>>,
  setTabs: Dispatch<SetStateAction<TabState[]>>,
  setConnectionGroups: Dispatch<SetStateAction<string[]>>,
) {
  useEffect(() => {
    fetch('/api/connections')
      .then((res) => res.json())
      .then((data: ConnectionProfile[]) => {
        setConnections(data);
        if (data.length > 0) {
          const wanted = initialTabs.tabs.find((x) => x.id === initialTabs.activeId)?.connectionId;
          const chosen = data.find((c) => c.id === wanted) ?? data[0];
          setCurrentConnection(chosen);
          // 접속이 없거나 삭제된 접속의 활성 탭은 선택된 접속에 연결
          setTabs((prev) =>
            prev.map((x) => (x.id === initialTabs.activeId && !data.some((c) => c.id === x.connectionId) ? { ...x, connectionId: chosen.id } : x)),
          );
        }
      })
      .catch((err) => console.error('Failed to load connections:', err));
    fetch('/api/connection-groups')
      .then((res) => (res.ok ? res.json() : []))
      .then((g: string[]) => setConnectionGroups(g))
      .catch(() => undefined);
  }, []);
}

/**
 * 현재 접속의 기본 스키마: undefined = 조회 중, null = 알 수 없음.
 * 이 조회가 접속을 고른 뒤 처음 여는 연결이므로, 실패하면 그 오류를 접속 오류(connError)로 돌려준다
 */
export function useCurrentSchema(currentConnection: ConnectionProfile | null) {
  const [currentSchema, setCurrentSchema] = useState<string | null | undefined>(undefined);
  const [connError, setConnError] = useState<string | null>(null);

  // 접속이 바뀌면 그 접속의 기본 스키마를 조회 (쿼리는 매번 새 세션에서 실행되므로 이 값이 실제 실행 스키마)
  useEffect(() => {
    setConnError(null);
    if (!currentConnection) {
      setCurrentSchema(null);
      return;
    }
    const kind = dbKindFromUrl(currentConnection.connection_url);
    if (kind === 'sqlite') {
      setCurrentSchema('main');
      return;
    }
    // 비밀번호를 아직 입력받지 않은 접속은 조회하지 않는다 (입력 창에서 접속한 뒤 다시 조회)
    if (currentConnection.login_required) {
      setCurrentSchema(null);
      return;
    }
    const sqlText = currentSchemaQuery(kind);
    if (!sqlText) {
      setCurrentSchema(null);
      return;
    }
    setCurrentSchema(undefined);
    const controller = new AbortController();
    postJson('/api/query/execute', {
      targets: [{ id: currentConnection.id, kind, connection_url: currentConnection.connection_url, sql: sqlText }],
    }, controller.signal)
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => {
        const o = d?.outcomes?.[0];
        const v = o?.success ? o.data?.rows?.[0]?.values?.[0] : null;
        setCurrentSchema(v && v.type !== 'Null' ? String(v.value) : null);
        if (o && !o.success) setConnError(String(o.error ?? 'connection failed'));
      })
      .catch((err) => {
        if ((err as { name?: string })?.name !== 'AbortError') setCurrentSchema(null);
      });
    return () => controller.abort();
  }, [currentConnection?.id, currentConnection?.connection_url, currentConnection?.login_required]);

  return { currentSchema, connError };
}

/**
 * 브라우저 활성 알림 (heartbeat): 이 페이지가 가진 수동 커밋 세션을 서버에 알린다.
 * 웹 모드 서버는 일정 시간 알림이 없는 세션을 비활성 브라우저의 것으로 보고 강제 종료(롤백)한다.
 * 응답(열린 세션 → 대기 변경 여부)으로 새로고침 후 표시를 복원하고, 강제 종료된 세션을 알아낸다.
 */
export function useTxHeartbeat(
  tabsRef: RefObject<TabState[]>,
  setTabs: Dispatch<SetStateAction<TabState[]>>,
  message: ReturnType<typeof useMessage>,
  t: TFunction,
) {
  useEffect(() => {
    const clientId = `page-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
    let stopped = false;
    const beat = () => {
      // 일반 탭은 탭 ID, 멀티 탭은 대상별 세션 ID (탭 ID::접속 ID)
      const sent = tabsRef.current.map((x) => ({
        id: x.id,
        targets: x.kind === 'multi' ? x.multiTargets : null,
      }));
      const ids = sent.flatMap((s) => (s.targets ? s.targets.map((c) => multiSessionId(s.id, c)) : [s.id]));
      postJson('/api/tx/heartbeat', { client_id: clientId, session_ids: ids })
        .then((r) => (r.ok ? r.json() : null))
        .then((m: Record<string, boolean> | null) => {
          if (!m || stopped) return;
          const sentOf = (id: string) => sent.find((s) => s.id === id);
          const closed = tabsRef.current.filter((x) => {
            const s = sentOf(x.id);
            if (!s || !x.txPending) return false;
            return s.targets ? s.targets.some((c) => x.multiTxPending[c] && !(multiSessionId(x.id, c) in m)) : !(x.id in m);
          });
          if (closed.length > 0) message.warning(t('tx.sessionClosed', { names: closed.map(tabLabelOf).join(', ') }));
          setTabs((prev) =>
            prev.map((x) => {
              const s = sentOf(x.id);
              if (!s) return x;
              if (s.targets) {
                const map = Object.fromEntries(s.targets.map((c) => [c, m[multiSessionId(x.id, c)] ?? false]));
                const pending = Object.values(map).some(Boolean);
                const same = x.txPending === pending && s.targets.every((c) => !!x.multiTxPending[c] === map[c]);
                return same ? x : { ...x, multiTxPending: map, txPending: pending };
              }
              const pending = m[x.id] ?? false;
              return x.txPending === pending ? x : { ...x, txPending: pending };
            }),
          );
        })
        .catch(() => undefined);
    };
    beat();
    const timer = setInterval(beat, 15_000);
    // 숨겨졌던 탭이 다시 보이면 바로 알린다 (숨긴 탭은 타이머가 느려진다)
    const onVisible = () => {
      if (document.visibilityState === 'visible') beat();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      stopped = true;
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []);
}

/**
 * 에디터 밖(그리드 등)에서도 전역 단축키 동작. 에디터 안에서는 Monaco 가 처리하므로 중복 실행 방지.
 * running: 활성 탭이 실행 중인지. 실행 중에는 취소 단축키도 받는다 (실행 버튼을 마우스로 누르면 포커스가 에디터를 떠난다)
 */
export function useGlobalShortcuts(settings: Settings, handleActionRef: RefObject<(id: ActionId) => void>, running: boolean) {
  useEffect(() => {
    const globalActions: ActionId[] = ['settings', 'switchTab', 'switchConnection', 'queryHistory', 'newTab', 'closeTab', 'closeTabAlt', 'toggleColumnMode', 'commandPalette', 'compareQueries', 'newTerminal'];
    // 터미널 안: 키 입력은 셸로 간다. 앱 단축키 중 이것만 받는다 (Ctrl+E·Ctrl+D 같은 셸 키를 가로채지 않도록)
    const terminalActions: ActionId[] = ['newTerminal', 'commandPalette', 'settings'];
    const onKey = (e: KeyboardEvent) => {
      const combo = comboFromEvent(e);
      if ((e.target as HTMLElement | null)?.closest?.('[data-terminal]')) {
        const id = combo ? terminalActions.find((a) => settings.keymap[a] === combo) : undefined;
        if (id) {
          e.preventDefault();
          handleActionRef.current(id);
        }
        return;
      }
      // Ctrl+Shift+I 등 브라우저 기본 동작(개발자 도구 등) 방지
      if (combo && combo === settings.keymap.toggleColumnMode) {
        e.preventDefault();
      }
      if ((e.target as HTMLElement | null)?.closest?.('.monaco-editor')) return;
      if (!combo) return;
      // 캡처 단계라 포커스된 영역보다 먼저 받는다. 그 영역이 직접 쓰는 단축키(data-local-keys)는 넘겨준다
      // (예: 결과 그리드의 Ctrl+Alt+N 은 NULL 입력이지 새 탭이 아니다)
      const owner = (e.target as HTMLElement | null)?.closest?.<HTMLElement>('[data-local-keys]');
      if (owner?.dataset.localKeys?.split(' ').includes(combo)) return;
      const id =
        running && settings.keymap.cancel === combo && canCancelFrom(e.target as Element | null)
          ? 'cancel'
          : globalActions.find((a) => settings.keymap[a] === combo);
      if (id) {
        e.preventDefault();
        handleActionRef.current(id);
      }
    };
    window.addEventListener('keydown', onKey, true);
    // 데스크톱 앱: WebView2 가 먹는 키(Ctrl+F4)를 앱이 받아 이 함수로 넘긴다 (그 키에 묶인 동작 실행)
    const w = window as unknown as { __dbtoolKey?: (combo: string) => void };
    w.__dbtoolKey = (combo: string) => {
      if (closeConfirmOpen()) return;
      const id = ACTION_IDS.find((a) => settings.keymap[a] === combo);
      if (id) handleActionRef.current(id);
    };
    return () => {
      window.removeEventListener('keydown', onKey, true);
      delete w.__dbtoolKey;
    };
  }, [settings.keymap, running]);
}

/**
 * 웹 빌드(브라우저): 브라우저 탭을 닫거나 새로고침할 때 "사이트를 나갈까요?" 를 묻는다.
 * Ctrl+F4 는 브라우저가 먼저 처리해 브라우저 탭을 닫으므로, 실수로 눌러도 작업을 잃지 않게 한다.
 * SQL 이 들어 있는 탭이 있을 때만 묻는다. 데스크톱 앱(window.ipc)은 앱을 닫을 때 useCloseGuard 가 묻는다.
 */
export function useLeaveGuard(hasWork: () => boolean) {
  const ref = useRef(hasWork);
  ref.current = hasWork;
  useEffect(() => {
    if ((window as unknown as { ipc?: unknown }).ipc) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      if (!ref.current()) return;
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', onBeforeUnload);
    return () => window.removeEventListener('beforeunload', onBeforeUnload);
  }, []);
}

/** 이 너비보다 좁으면 오른쪽 패널을 접는다 / 사이드바를 서랍으로 바꾼다 (px) */
export const NARROW_RIGHT = 900;
export const NARROW_SIDEBAR = 640;

/** 창 크기 (바뀌면 다시 그린다) */
export function useViewport(): { w: number; h: number } {
  const [size, setSize] = useState(() => ({ w: window.innerWidth, h: window.innerHeight }));
  useEffect(() => {
    const onResize = () => setSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);
  return size;
}

