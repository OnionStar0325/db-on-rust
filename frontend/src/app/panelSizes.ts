/**
 * 결과 영역의 크기. 상태에는 사용자가 정한 크기를 그대로 두고, 그릴 때마다 지금 창에 맞춰 줄인다.
 * 그래서 창을 줄였다가 다시 키우면 정한 크기로 돌아온다.
 */

/** 크기 조절 선(ResizeHandle)의 두께 */
const HANDLE = 3;
/** 상태 표시줄(StatusBar, h-6) 높이 */
const STATUS_BAR = 24;
/** 편집기 영역(탭, 도구 모음, 편집기)에 남기는 최소 높이 */
const MIN_EDITOR = 160;
export const MIN_BOTTOM = 100;

export const clamp = (v: number, min: number, max: number) => Math.min(Math.max(min, max), Math.max(min, v));

/** 결과 영역의 최대 높이. 창이 아주 낮으면 편집기와 반씩 나눈다 */
export const maxBottom = (viewportH: number) => {
  const space = Math.max(0, viewportH - STATUS_BAR - HANDLE);
  return Math.max(space - MIN_EDITOR, Math.floor(space / 2));
};
