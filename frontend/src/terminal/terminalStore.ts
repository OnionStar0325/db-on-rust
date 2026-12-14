/**
 * 하단 패널의 통합 터미널 세션들.
 *
 * 세션 하나 = xterm.js 화면 하나 + 서버 셸(WebSocket /api/terminal/ws) 하나.
 * 하단 패널을 다른 탭(결과 그리드 등)으로 바꾸거나 다시 그려도 셸이 끊기지 않도록 React 밖(이 모듈)에 둔다.
 * 화면은 세션마다 만든 host 요소에 한 번 열고, 패널은 보고 있는 세션의 host 를 자기 영역에 붙인다.
 */
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { comboFromEvent } from '../settings/keymap';
import { EDITOR_FONT_FAMILY } from '../settings/defaults';

export interface ShellInfo {
  id: string;
  name: string;
  path: string;
  args: string[];
}

export interface ShellList {
  /** 터미널을 쓸 수 있는지 (원격 허용 모드 서버면 false) */
  enabled: boolean;
  shells: ShellInfo[];
  /** 서버가 정한 기본 셸 ID */
  default: string | null;
}

export interface TermSession {
  id: string;
  shellId: string;
  /** 탭 이름 (셸 이름, 같은 셸이 여럿이면 번호를 붙인다) */
  title: string;
  /** 셸이 끝났으면 종료 코드 (알 수 없으면 null). 실행 중이면 undefined */
  exitCode?: number | null;
  /** 열지 못한 이유 */
  error?: string;
}

interface Live {
  info: TermSession;
  host: HTMLDivElement;
  term: Terminal;
  fit: FitAddon;
  ws: WebSocket | null;
  opened: boolean;
  labels: TermLabels;
}

/** 터미널 안에 쓰는 안내 문구 (화면 언어) */
export interface TermLabels {
  exited: (code: number | null) => string;
  failed: (reason: string) => string;
}

// 터미널 색: DESIGN.md color.bg / color.syntax.text / color.text / color.editor.selection (SQL 에디터와 같은 값)
const THEME = {
  background: '#1e1f22',
  foreground: '#BCBEC4',
  cursor: '#dfe1e5',
  cursorAccent: '#1e1f22',
  selectionBackground: '#214283',
};

let lives: Live[] = [];
let activeId: string | null = null;
let snapshot: { sessions: TermSession[]; activeId: string | null } = { sessions: [], activeId: null };
const listeners = new Set<() => void>();
/** 터미널이 셸로 보내지 않고 앱에 넘길 단축키 (새 터미널, 명령 팔레트 등) */
let appKeys = new Set<string>();
let seq = 0;

const emit = () => {
  snapshot = { sessions: lives.map((l) => ({ ...l.info })), activeId };
  listeners.forEach((f) => f());
};

export const subscribe = (f: () => void) => {
  listeners.add(f);
  return () => {
    listeners.delete(f);
  };
};
export const getSnapshot = () => snapshot;

export const setAppKeys = (combos: string[]) => {
  appKeys = new Set(combos.filter(Boolean));
};

let shellsPromise: Promise<ShellList> | null = null;
/** 서버의 셸 목록 (한 번 읽어 둔다. 실패하면 다음에 다시 읽는다) */
export const fetchShells = (): Promise<ShellList> => {
  if (!shellsPromise) {
    shellsPromise = fetch('/api/terminal/shells')
      .then((r) => (r.ok ? (r.json() as Promise<ShellList>) : { enabled: false, shells: [], default: null }))
      .catch((err) => {
        shellsPromise = null;
        throw err;
      });
  }
  return shellsPromise;
};

/** 같은 셸의 다음 탭 이름: pwsh, pwsh (2), ... */
const titleFor = (name: string) => {
  const used = new Set(lives.map((l) => l.info.title));
  if (!used.has(name)) return name;
  for (let i = 2; ; i++) if (!used.has(`${name} (${i})`)) return `${name} (${i})`;
};

/**
 * 새 터미널 세션을 만든다 (화면은 패널에 붙일 때 연다). 보고 있는 세션이 된다.
 * shell: 열 셸 (null 이면 서버 기본 셸)
 */
export const createSession = (shell: ShellInfo | null, labels: TermLabels, fontSize = 13): string => {
  const id = `term-${Date.now().toString(36)}-${++seq}`;
  const host = document.createElement('div');
  host.style.width = '100%';
  host.style.height = '100%';
  const term = new Terminal({
    fontFamily: EDITOR_FONT_FAMILY,
    fontSize,
    cursorBlink: true,
    scrollback: 5000,
    theme: THEME,
    allowProposedApi: false,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  const live: Live = { info: { id, shellId: shell?.id ?? '', title: titleFor(shell?.name ?? 'terminal') }, host, term, fit, ws: null, opened: false, labels };
  term.attachCustomKeyEventHandler((e) => {
    if (e.type !== 'keydown') return true;
    const combo = comboFromEvent(e);
    // 앱 단축키는 셸로 보내지 않는다 (전역 단축키 처리기가 실행한다)
    if (combo && appKeys.has(combo)) return false;
    // Ctrl+V / Ctrl+Shift+V 는 붙여넣기: 셸에 ^V 를 보내지 않고 브라우저의 붙여넣기(paste 이벤트)로 넘긴다
    if (combo === 'Ctrl+V' || combo === 'Ctrl+Shift+V') return false;
    // 선택 영역이 있으면 Ctrl+C 는 복사 (없으면 셸로 인터럽트), Ctrl+Shift+C 는 언제나 복사
    if ((combo === 'Ctrl+C' && term.hasSelection()) || combo === 'Ctrl+Shift+C') {
      const text = term.getSelection();
      if (text) void navigator.clipboard?.writeText(text).catch(() => undefined);
      term.clearSelection();
      e.preventDefault();
      return false;
    }
    return true;
  });
  lives = [...lives, live];
  activeId = id;
  emit();
  return id;
};

const connect = (live: Live) => {
  const { term } = live;
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  const q = new URLSearchParams({ shell: live.info.shellId, cols: String(term.cols), rows: String(term.rows) });
  const ws = new WebSocket(`${proto}://${location.host}/api/terminal/ws?${q}`);
  ws.binaryType = 'arraybuffer';
  live.ws = ws;
  const enc = new TextEncoder();
  const labels = live.labels;
  const finish = (code: number | null) => {
    if (live.info.exitCode !== undefined) return;
    live.info = { ...live.info, exitCode: code };
    term.write(`\r\n\x1b[2m${labels.exited(code)}\x1b[0m\r\n`);
    emit();
  };
  ws.onmessage = (ev) => {
    if (ev.data instanceof ArrayBuffer) {
      term.write(new Uint8Array(ev.data));
      return;
    }
    try {
      const msg = JSON.parse(String(ev.data)) as { type: string; code?: number | null; message?: string };
      if (msg.type === 'exit') finish(msg.code ?? null);
      else if (msg.type === 'error') {
        live.info = { ...live.info, error: msg.message ?? '' };
        term.write(`\x1b[31m${labels.failed(msg.message ?? '')}\x1b[0m\r\n`);
        emit();
      }
    } catch {
      /* 알 수 없는 메시지 */
    }
  };
  ws.onclose = () => {
    // 서버가 끊음 (서버 종료 등): 셸이 끝난 것으로 본다
    if (live.info.exitCode === undefined && !live.info.error) finish(null);
  };
  term.onData((d) => {
    if (ws.readyState === WebSocket.OPEN) ws.send(enc.encode(d));
  });
  term.onBinary((d) => {
    if (ws.readyState !== WebSocket.OPEN) return;
    const bytes = new Uint8Array(d.length);
    for (let i = 0; i < d.length; i++) bytes[i] = d.charCodeAt(i) & 0xff;
    ws.send(bytes);
  });
  term.onResize(({ cols, rows }) => {
    if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: 'resize', cols, rows }));
  });
};

/** 패널 영역(container)에 세션 화면을 붙인다. 처음 붙일 때 화면을 열고 셸에 연결한다 */
export const attach = (id: string, container: HTMLElement, focus = false) => {
  const live = lives.find((l) => l.info.id === id);
  if (!live) return;
  if (live.host.parentElement !== container) container.replaceChildren(live.host);
  if (!live.opened) {
    live.term.open(live.host);
    live.opened = true;
    fitSession(id);
    connect(live);
  } else {
    fitSession(id);
  }
  if (focus) live.term.focus();
};

/** 보이는 영역 크기에 맞춰 행·열 수를 다시 정한다 (보이지 않으면 그대로) */
export const fitSession = (id: string | null) => {
  const live = lives.find((l) => l.info.id === id);
  if (!live || !live.opened || !live.host.isConnected || live.host.clientWidth === 0 || live.host.clientHeight === 0) return;
  try {
    live.fit.fit();
  } catch {
    /* 크기를 잴 수 없는 상태 */
  }
};

export const focusSession = (id: string | null) => {
  lives.find((l) => l.info.id === id)?.term.focus();
};

export const setActive = (id: string) => {
  if (activeId === id || !lives.some((l) => l.info.id === id)) return;
  activeId = id;
  emit();
};

/** 세션을 닫는다 (셸 프로세스도 끝난다) */
export const closeSession = (id: string) => {
  const idx = lives.findIndex((l) => l.info.id === id);
  if (idx < 0) return;
  const live = lives[idx];
  if (live.ws) {
    live.ws.onclose = null;
    live.ws.close();
  }
  live.term.dispose();
  live.host.remove();
  lives = lives.filter((l) => l !== live);
  if (activeId === id) activeId = lives[Math.min(idx, lives.length - 1)]?.info.id ?? null;
  emit();
};
