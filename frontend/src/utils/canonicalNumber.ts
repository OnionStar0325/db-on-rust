const NUMBER = /^([+-]?)(\d*)(?:\.(\d*))?(?:[eE]([+-]?\d{1,6}))?$/;

/** 이보다 긴 지수는 0 을 채우지 않고 지수로 적는다 */
const MAX_PAD = 400;

/**
 * 십진수 표기를 값이 같으면 같은 문자열이 되게 맞춘다 (1.0 → 1, 1e3 → 1000, -0.50 → -0.5).
 * 부동소수점을 거치지 않으므로 자릿수가 많아도 값이 바뀌지 않는다. 숫자 표기가 아니면 null.
 */
export const canonicalNumber = (text: string): string | null => {
  const m = NUMBER.exec(text.trim());
  if (!m) return null;
  const frac = m[3] ?? '';
  let digits = m[2] + frac;
  if (digits === '') return null;
  let exp = Number(m[4] ?? 0) - frac.length;
  digits = digits.replace(/^0+/, '');
  if (digits === '') return '0';
  let end = digits.length;
  while (digits.charCodeAt(end - 1) === 48) end--;
  exp += digits.length - end;
  digits = digits.slice(0, end);
  const sign = m[1] === '-' ? '-' : '';
  if (Math.abs(exp) > MAX_PAD) return `${sign}${digits}e${exp}`;
  if (exp >= 0) return sign + digits + '0'.repeat(exp);
  const point = digits.length + exp;
  return point > 0 ? `${sign}${digits.slice(0, point)}.${digits.slice(point)}` : `${sign}0.${'0'.repeat(-point)}${digits}`;
};

/**
 * 숫자 표기 둘을 값으로 비교한다 (음수: a 가 작음, 0: 같음). 자릿수가 많아도 정확하다.
 * JS 숫자로 바꿀 때의 반올림은 순서를 바꾸지 않으므로, 바꾼 값이 다르면 그 차이가 답이고 같을 때만 자릿수를 본다.
 */
export const compareNumberText = (a: string, b: string): number => {
  const d = Number(a) - Number(b);
  if (d) return d;
  const x = canonicalNumber(a);
  const y = canonicalNumber(b);
  if (x === null || y === null || x === y) return 0;
  const [xi, xf = ''] = x.replace('-', '').split('.');
  const [yi, yf = ''] = y.replace('-', '').split('.');
  const order = (p: string, q: string) => (p < q ? -1 : p > q ? 1 : 0);
  const r = xi.length - yi.length || order(xi, yi) || order(xf, yf);
  return x.startsWith('-') ? -r : r;
};
