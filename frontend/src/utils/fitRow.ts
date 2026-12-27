/**
 * 넘치지 않는 가장 작은 줄임 단계 수를 찾는다. 0 = 줄이지 않음.
 * overflows(n): 앞에서부터 n 단계를 적용했을 때 넘치는지. 모든 단계를 적용해도 넘치면 count
 */
export const firstFit = (count: number, overflows: (n: number) => boolean): number => {
  let n = 0;
  while (overflows(n) && n < count) n++;
  return n;
};

/** 줄이나 그 안의 묶음에서 내용이 넘치는지 (소수점 너비의 반올림 차이 1px 은 넘침으로 보지 않는다) */
const isOverflowing = (row: HTMLElement): boolean =>
  [row, ...row.children].some((el) => el.scrollWidth > el.clientWidth + 1);

/** 줄이 넘치지 않을 때까지 steps 를 앞에서부터 data-compact 에 적용한다 */
export const fitRow = (row: HTMLElement, steps: readonly string[]) => {
  firstFit(steps.length, (n) => {
    const value = steps.slice(0, n).join(' ');
    if (row.dataset.compact !== value) row.dataset.compact = value;
    return isOverflowing(row);
  });
};
