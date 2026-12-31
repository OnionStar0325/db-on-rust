import { isMac } from './keyLabel';

/**
 * 브라우저(웹 빌드)·WebView2(데스크톱 앱)의 기본 단축키를 막는다.
 * 앱 화면에서 Ctrl+P(인쇄), Ctrl+S(페이지 저장), Ctrl+A(페이지 전체 선택) 같은 브라우저 동작이 끼어들지 않게 한다.
 *
 * 버블 단계에서 기본 동작만 막는다(preventDefault): 에디터·그리드·사이드바 같은 영역이 먼저 자기 단축키를 처리하고,
 * 처리하지 않은 키의 브라우저 기본 동작만 없앤다. 전파는 막지 않는다.
 * 입력란·에디터 안에서는 텍스트 편집 키(전체 선택·복사·붙여넣기·잘라내기·되돌리기)는 그대로 둔다.
 * macOS 의 메뉴 단축키(⌘Q 종료, ⌘H 가리기, ⌘M 최소화, ⌃⌘F 전체 화면)는 막지 않는다: WebKit 은 페이지가 막은 키를 메뉴로 넘기지 않는다.
 * 새로고침(F5, Ctrl+R)은 나가기 확인(useLeaveGuard)이 있고, 개발자 도구(F12)와 화면 확대/축소(Ctrl +/-/0)는 접근성·진단을 위해 둔다.
 */

/** 막을 브라우저 단축키 (comboFromEvent 형식이 아니라 소문자 키 기준) */
const BLOCKED_CTRL = new Set(['a', 'p', 's', 'o', 'u', 'g', 'h', 'j', 'd', 'f', 'e', 'k', 'l', 'n', 'b', 'i', 'm', 'q', 'y']);
/** Ctrl+Shift+키 */
const BLOCKED_CTRL_SHIFT = new Set(['a', 'b', 'o', 'p', 's', 'm', 'n', 'delete', 'y', 'e']);
/** 수식키 없이 막을 기능키 (찾기 다음, 캐럿 브라우징, 주소 표시줄 등) */
const BLOCKED_PLAIN = new Set(['f3', 'f6', 'f7', 'f10']);
/** 텍스트를 다루는 곳에서 그대로 둘 편집 키 */
const TEXT_KEYS = new Set(['a', 'c', 'v', 'x', 'z', 'y']);

/** 입력란, 편집 가능한 영역, Monaco 에디터 안인지 */
const isTextTarget = (el: Element | null): boolean => {
  if (!el) return false;
  if (el.closest('.monaco-editor')) return true;
  const tag = el.tagName;
  if (tag === 'TEXTAREA' || (el as HTMLElement).isContentEditable) return true;
  if (tag === 'INPUT') {
    const type = (el as HTMLInputElement).type;
    return !['checkbox', 'radio', 'button', 'submit', 'reset', 'range', 'color', 'file'].includes(type);
  }
  return false;
};

/** 열려 있는 창(모달, 팔레트)의 바탕. aria-hidden 은 좁은 화면의 사이드바 뒤 가림막이다 */
const OPEN_DIALOG = '.fixed.inset-0:not([aria-hidden]), [aria-modal="true"]';

/**
 * 에디터 밖에서 누른 실행 취소 단축키를 앱이 받아도 되는지.
 * 글자를 입력하는 곳과, 창이 열려 있는 동안에는 받지 않는다 (그 키는 입력란이나 창의 것이다)
 */
export const canCancelFrom = (target: Element | null, doc: Pick<Document, 'querySelector'> = document): boolean =>
  !isTextTarget(target) && !target?.closest('[role="dialog"], [role="alertdialog"]') && !doc.querySelector(OPEN_DIALOG);

type KeyPress = { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean };

/** macOS 앱·윈도우 메뉴의 ⌘ 단축키 (데스크톱 앱은 mac_menu.rs, 웹 빌드는 브라우저 메뉴) */
const MAC_MENU_CMD = new Set(['q', 'h', 'm']);

/**
 * macOS 메뉴의 단축키인지. WKWebView 는 키를 페이지에 먼저 주고, 페이지가 preventDefault 하지 않은 키만 메뉴로 다시 보낸다.
 * ⌃Q 처럼 Control 로 누른 키는 메뉴 단축키가 아니다
 */
export const isMacMenuKey = (e: KeyPress): boolean => {
  if (!e.metaKey || e.altKey || e.shiftKey) return false;
  const key = e.key.toLowerCase();
  return e.ctrlKey ? key === 'f' : MAC_MENU_CMD.has(key);
};

/** 이 키의 브라우저 기본 동작을 막아야 하는지 */
export const shouldBlockBrowserKey = (
  e: KeyPress,
  target: Element | null,
  mac: boolean = isMac(),
): boolean => {
  if (mac && isMacMenuKey(e)) return false;
  const key = e.key.toLowerCase();
  const ctrl = e.ctrlKey || e.metaKey;
  if (!ctrl) return !e.altKey && !e.shiftKey && BLOCKED_PLAIN.has(key);
  if (e.altKey) return false;
  if (e.shiftKey) return BLOCKED_CTRL_SHIFT.has(key);
  if (TEXT_KEYS.has(key) && isTextTarget(target)) return false;
  return BLOCKED_CTRL.has(key);
};

/**
 * Ctrl+F: 포커스가 있는 영역(사이드바, 결과 그리드 패널, 오른쪽 패널 — `data-find-scope`)의 검색 필드(`data-find-input`)로
 * 포커스를 옮기고 입력한 글자를 선택한다. 에디터 안은 에디터의 찾기를 쓰고, 영역에 검색 필드가 없으면 아무것도 하지 않는다.
 * 옮겼으면 true
 */
export const focusFindInput = (e: KeyPress, target: Element | null): boolean => {
  if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== 'f') return false;
  if (!target || target.closest('.monaco-editor')) return false;
  const scope = target.closest('[data-find-scope]');
  const input = scope?.querySelector<HTMLInputElement>('input[data-find-input]');
  if (!input || input === target) return false;
  input.focus();
  input.select();
  return true;
};

export const blockBrowserKeys = (): (() => void) => {
  // 포커스를 받지 않는 곳(JSON View 내용 등)을 클릭하면 포커스가 body 에 남는다: 마지막으로 누른 위치로 영역을 정한다
  let lastPointer: Element | null = null;
  const onPointer = (e: PointerEvent) => {
    lastPointer = e.target as Element | null;
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented) return;
    // ⌃⌘F(전체 화면)를 아래의 찾기(Ctrl+F)로 받지 않도록 먼저 거른다
    if (isMac() && isMacMenuKey(e)) return;
    const target = e.target === document.body && lastPointer?.isConnected ? lastPointer : (e.target as Element | null);
    if (focusFindInput(e, target)) {
      e.preventDefault();
      return;
    }
    if (shouldBlockBrowserKey(e, e.target as Element | null)) e.preventDefault();
  };
  window.addEventListener('pointerdown', onPointer, true);
  window.addEventListener('keydown', onKey);
  return () => {
    window.removeEventListener('pointerdown', onPointer, true);
    window.removeEventListener('keydown', onKey);
  };
};
