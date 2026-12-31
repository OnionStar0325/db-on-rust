import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { isMac } from '../utils/keyLabel';
import { isMacMenuKey } from '../utils/browserKeys';
import { activeWork, subscribeWork } from '../utils/activeWork';
import { Unfinished, nothingUnfinished } from './unfinished';

/**
 * 데스크톱 앱: 닫기 전 확인.
 *
 * 앱(crates/db-desktop/src/closing.rs)은 닫기 요청을 받으면 `__dbtoolAskClose` 를 부르고, 이 페이지는 IPC 로 답한다.
 *   close:ready:<안내>  물을 수 있다. 안내는 화면이 응답하지 않을 때 앱이 창 제목에 붙이는 문구
 *   close:unready       화면을 새로 고치거나 내렸다
 *   close:asking        확인 창을 띄웠다 (떠 있을 때 다시 물어도 같은 창을 두고 답만 한다)
 *   close:stay / close:go
 * 웹판(브라우저)에는 window.ipc 가 없고 useLeaveGuard 가 따로 묻는다.
 */
declare global {
  interface Window {
    __dbtoolAskClose?: () => void;
  }
}

const post = (message: string) => window.ipc?.postMessage(`close:${message}`);

// ---- 확인 창이 떠 있는 동안의 키 입력.
// 다른 대화상자와 단축키도 window 의 캡처 단계에서 키를 받으므로, 먼저 받도록 화면을 그리기 전에 등록한다
let dialogKeys: ((e: KeyboardEvent) => void) | null = null;
window.addEventListener('keydown', (e) => dialogKeys?.(e), true);

/** 닫기 확인 창이 떠 있는지 */
export const closeConfirmOpen = () => dialogKeys !== null;

/** 확인 창의 키: Esc 는 닫지 않기, Tab 은 두 버튼 사이에서만 옮긴다. 다른 키는 뒤의 화면에 가지 않는다 */
export const useDialogKeys = (buttons: () => (HTMLButtonElement | null)[], onStay: () => void) => {
  const ref = useRef({ buttons, onStay });
  ref.current = { buttons, onStay };
  useEffect(() => {
    dialogKeys = (e) => {
      e.stopImmediatePropagation();
      const [stay, leave] = ref.current.buttons();
      const at = e.target as Element | null;
      const inside = !!at && (at === stay || at === leave);
      if (inside && (e.key === 'Enter' || e.key === ' ')) return;
      // Alt+F4 와 macOS 메뉴 단축키(⌘Q)는 앱이 받는다
      if (!e.altKey && !(isMac() && isMacMenuKey(e))) e.preventDefault();
      if (e.key === 'Escape') ref.current.onStay();
      else if (e.key === 'Tab') (at === stay ? leave : stay)?.focus();
      else if (!inside) stay?.focus();
    };
    return () => {
      dialogKeys = null;
    };
  }, []);
};

/**
 * 앱의 물음에 답한다. collect: 지금 닫으면 잃는 것 (부를 때의 최신 상태).
 * 확인 창을 띄울 때면 그 내용을, 아니면 null 을 돌려준다
 */
export function useCloseGuard(collect: () => Unfinished, stuckHint: string) {
  /** 앱이 물은 횟수. 0 이면 확인 창이 없다 */
  const [asked, setAsked] = useState(0);
  const collectRef = useRef(collect);
  collectRef.current = collect;
  // 확인 창이 떠 있는 동안 내보내기 등이 끝나면 다시 그린다
  useSyncExternalStore(subscribeWork, activeWork);

  useEffect(() => {
    if (!window.ipc) return;
    window.__dbtoolAskClose = () => {
      // 입력하고 있는 셀의 값을 적용하지 않은 변경으로 넣는다 (다른 곳을 눌렀을 때와 같다)
      const el = document.activeElement;
      if (el instanceof HTMLElement && el.closest('tr[data-editing]')) flushSync(() => el.blur());
      if (nothingUnfinished(collectRef.current())) {
        setAsked(0);
        post('go');
      } else {
        setAsked((n) => n + 1);
      }
    };
    const onHide = () => post('unready');
    window.addEventListener('pagehide', onHide);
    post(`ready:${stuckHint}`);
    return () => {
      window.removeEventListener('pagehide', onHide);
      delete window.__dbtoolAskClose;
      post('unready');
    };
  }, [stuckHint]);

  // 확인 창을 화면에 그린 뒤에 답한다
  useEffect(() => {
    if (asked > 0) post('asking');
  }, [asked]);

  return {
    work: asked > 0 ? collect() : null,
    stay: () => {
      setAsked(0);
      post('stay');
    },
    leave: () => post('go'),
  };
}
