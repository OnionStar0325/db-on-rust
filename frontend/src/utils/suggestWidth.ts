/** 자동 완성 팝업이 내용(이름 + 타입)에 맞춰 넓어질 수 있는 최대 폭: 에디터 폭의 비율 */
export const SUGGEST_MAX_WIDTH_RATIO = 0.5;

/**
 * 자동 완성 팝업이 긴 이름까지 보이도록 넓어지는 상한을 에디터 폭의 `ratio` 로 둔다.
 * Monaco 의 `suggest.fitWidthToDetails` 는 내용 폭(`_measureContentWidth`)만큼 넓히되 에디터 폭 전체까지 허용하므로,
 * 위젯의 측정값을 에디터 폭 × ratio 로 자른다. 기본 폭(430px)보다 좁아지지는 않고, 사용자가 끌어서 바꾼 크기는 그대로 따른다.
 * 내부 API 라 구조가 바뀌면 아무것도 하지 않는다 (Monaco 기본 동작).
 */
export function limitSuggestWidth(editor: any, ratio: number): boolean {
  try {
    const widget = editor.getContribution?.('editor.contrib.suggestController')?.widget?.value;
    const measure = widget?._measureContentWidth;
    if (typeof measure !== 'function') return false;
    widget._measureContentWidth = function (this: unknown, ...args: unknown[]) {
      const width: number = measure.apply(this, args);
      const cap = Math.floor((editor.getLayoutInfo?.().width ?? 0) * ratio);
      return cap > 0 ? Math.min(width, cap) : width;
    };
    return true;
  } catch {
    return false;
  }
}
