import { useCallback, useRef } from 'react';

/**
 * 렌더마다 새로 만들어지는 핸들러를 참조가 고정된 함수로 감싼다.
 * 호출 시에는 항상 가장 최근 렌더의 클로저를 실행하므로 상태가 낡지 않으며,
 * React.memo 로 감싼 자식에게 넘겨도 불필요한 리렌더를 일으키지 않는다.
 * (렌더 중에는 호출하지 말 것 — 이벤트/이펙트 전용)
 */
export function useStableCallback<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const ref = useRef(fn);
  ref.current = fn;
  return useCallback((...args: A) => ref.current(...args), []);
}
