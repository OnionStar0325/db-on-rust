/**
 * 사이드바·오른쪽 패널·결과 영역의 크기. 상태에는 사용자가 정한 크기를 그대로 두고, 그릴 때마다 지금 창에 맞춰 줄인다.
 * 그래서 창을 줄였다가 다시 키우면 정한 크기로 돌아온다.
 */

/** 크기 조절 선(ResizeHandle)의 두께 */
const HANDLE = 3;
/** 상태 표시줄(StatusBar, h-6) 높이 */
const STATUS_BAR = 24;
/** 접은 오른쪽 패널(RightPanel, w-7) 너비 */
const RIGHT_CLOSED = 28;

/** 가운데(편집기와 결과)에 남기는 최소 너비: 결과 도구 모음이 한 줄에 들어가고, 편집기 도구 모음은 가로로 스크롤해 쓴다 */
export const MIN_MAIN = 360;
export const MIN_SIDEBAR = 160;
export const MIN_RIGHT = 220;
export const MAX_SIDEBAR = 600;
export const MAX_RIGHT = 800;
/** 편집기 영역(탭, 도구 모음, 편집기)에 남기는 최소 높이 */
const MIN_EDITOR = 160;
export const MIN_BOTTOM = 100;

export const clamp = (v: number, min: number, max: number) => Math.min(Math.max(min, max), Math.max(min, v));

/** right: 가운데 옆에 자리를 차지하는 오른쪽 패널. closed 는 접힌 것, overlay 는 위에 겹쳐 띄운 것 */
export type RightMode = 'open' | 'closed' | 'overlay';

/** 양옆 패널이 함께 쓸 수 있는 너비 (사이드바와 열린 오른쪽 패널) */
const sideSpace = (viewportW: number, right: RightMode) =>
  viewportW - MIN_MAIN - HANDLE - (right === 'open' ? HANDLE : right === 'closed' ? RIGHT_CLOSED : 0);

/** 정한 너비를 지금 창에 맞춘다. 모자라면 두 패널을 최소 너비를 넘는 만큼에 비례해 줄인다 */
export const fitSides = (viewportW: number, sidebar: number, rightW: number, right: RightMode): { sidebar: number; right: number } => {
  const space = sideSpace(viewportW, right);
  if (right !== 'open') return { sidebar: Math.max(MIN_SIDEBAR, Math.min(sidebar, space)), right: rightW };
  if (sidebar + rightW <= space) return { sidebar, right: rightW };
  const extraSide = Math.max(0, sidebar - MIN_SIDEBAR);
  const extraRight = Math.max(0, rightW - MIN_RIGHT);
  const extra = Math.max(0, space - MIN_SIDEBAR - MIN_RIGHT);
  const side = MIN_SIDEBAR + (extraSide + extraRight > 0 ? Math.floor((extra * extraSide) / (extraSide + extraRight)) : 0);
  return { sidebar: side, right: MIN_RIGHT + Math.max(0, extra - (side - MIN_SIDEBAR)) };
};

/** 끌어서 넓힐 수 있는 사이드바의 최대 너비 (오른쪽 패널은 밀지 않는다) */
export const maxSidebar = (viewportW: number, rightW: number, right: RightMode) =>
  Math.min(MAX_SIDEBAR, sideSpace(viewportW, right) - (right === 'open' ? rightW : 0));

/** 끌어서 넓힐 수 있는 오른쪽 패널의 최대 너비 (사이드바는 밀지 않는다) */
export const maxRight = (viewportW: number, sidebar: number) => Math.min(MAX_RIGHT, sideSpace(viewportW, 'open') - sidebar);

/** 결과 영역의 최대 높이. 창이 아주 낮으면 편집기와 반씩 나눈다 */
export const maxBottom = (viewportH: number) => {
  const space = Math.max(0, viewportH - STATUS_BAR - HANDLE);
  return Math.max(space - MIN_EDITOR, Math.floor(space / 2));
};
