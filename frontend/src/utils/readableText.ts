/** 배경색(#rgb / #rrggbb) 위에서 더 잘 읽히는 글자색: color.bg(#1e1f22) 와 흰색 중 대비가 큰 쪽 */
const DARK = '#1e1f22';
const LIGHT = '#ffffff';

const luminance = (hex: string): number | null => {
  let h = hex.trim().replace(/^#/, '');
  if (h.length === 3) h = h.split('').map((c) => c + c).join('');
  if (!/^[0-9a-f]{6}$/i.test(h)) return null;
  const ch = (i: number) => {
    const v = parseInt(h.slice(i, i + 2), 16) / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * ch(0) + 0.7152 * ch(2) + 0.0722 * ch(4);
};

const contrast = (a: number, b: number) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);

export const readableTextOn = (bg: string): string => {
  const l = luminance(bg);
  if (l === null) return LIGHT;
  return contrast(l, luminance(DARK)!) >= contrast(l, 1) ? DARK : LIGHT;
};
