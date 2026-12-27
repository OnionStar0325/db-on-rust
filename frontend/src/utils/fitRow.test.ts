import { describe, expect, it } from 'vitest';
import { firstFit, fitRow } from './fitRow';

/** 너비가 available 인 줄: 줄이지 않은 내용은 content, 단계마다 saves 만큼 줄어든다 */
const fakeRow = (available: number, content: number, saves: Record<string, number>) => {
  const dataset: { compact?: string } = {};
  const group = {
    clientWidth: available,
    get scrollWidth() {
      const used = (dataset.compact ?? '').split(' ').reduce((w, s) => w - (saves[s] ?? 0), content);
      return Math.max(available, used);
    },
  };
  return { dataset, clientWidth: available, scrollWidth: available, children: [group] } as unknown as HTMLElement;
};

const STEPS = ['db', 'time', 'labels'];
const SAVES = { db: 50, time: 60, labels: 100 };

describe('firstFit', () => {
  it('stops at the first step that fits', () => {
    expect(firstFit(3, (n) => n < 2)).toBe(2);
    expect(firstFit(3, () => false)).toBe(0);
  });

  it('applies every step when nothing fits', () => {
    expect(firstFit(3, () => true)).toBe(3);
  });
});

describe('fitRow', () => {
  it('changes nothing when the content fits, including a 1px rounding difference', () => {
    for (const width of [500, 499]) {
      const row = fakeRow(width, 500, SAVES);
      fitRow(row, STEPS);
      expect(row.dataset.compact).toBe('');
    }
  });

  it('drops the least important items first, only as many as needed', () => {
    const row = fakeRow(400, 500, SAVES);
    fitRow(row, STEPS);
    expect(row.dataset.compact).toBe('db time');
  });

  it('brings items back when there is room again', () => {
    const row = fakeRow(500, 500, SAVES);
    row.dataset.compact = 'db time labels';
    fitRow(row, STEPS);
    expect(row.dataset.compact).toBe('');
  });
});
