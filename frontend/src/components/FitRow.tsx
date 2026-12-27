import React, { useLayoutEffect, useRef } from 'react';
import { fitRow } from '../utils/fitRow';

/**
 * 한 줄 도구 모음. 내용이 넘치면 steps 를 앞에서부터 하나씩 적용한다 (덜 중요한 것을 먼저 둔다).
 * 적용한 단계는 data-compact 에 공백으로 이어 적고, 안의 요소는 group-data-[compact~=단계]/fit:... 클래스로 줄인다.
 * 화면 폭이 아니라 이 줄의 폭과 실제 글자 너비로 정하므로 사이드바 너비, 언어, 글꼴, 값의 길이가 달라도 맞는다.
 * 너비·높이를 바꾸는 요소에는 transition-none 을 붙인다: 동작 줄이기 규칙(index.css)이 모든 요소에 아주 짧은 트랜지션을 걸어, 바꾼 크기가 바로 재어지지 않는다.
 * steps 는 고정 참조로 넘긴다
 */
export const FitRow: React.FC<{ steps: readonly string[]; className: string; children: React.ReactNode }> = ({ steps, className, children }) => {
  const ref = useRef<HTMLDivElement>(null);
  // 내용이 바뀔 때 (화면에 그리기 전에 맞춘다)
  useLayoutEffect(() => {
    if (ref.current) fitRow(ref.current, steps);
  });
  // 너비가 바뀔 때 (창 크기, 사이드바, 오른쪽 패널)
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(() => fitRow(el, steps));
    ro.observe(el);
    return () => ro.disconnect();
  }, [steps]);
  return (
    <div ref={ref} className={`group/fit transition-none ${className}`}>
      {children}
    </div>
  );
};
